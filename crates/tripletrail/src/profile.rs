//! The profile of a dataset (#137): what it contains, for generated shapes and the readers that
//! work from them (map, describe pages, search, OGC API Features, REST API).
//!
//! Per class: how many instances, and from a sample of them the properties they use, how
//! often, with which kinds of values (datatypes, languages, target classes, the values
//! themselves for small code lists), the label properties, and the paths by which they reach
//! a geometry (direct, `geo:hasGeometry/geo:asWKT`, or through up to [`MAX_HOPS`] links, such
//! as `era:netReference/geo:hasGeometry/geo:asWKT`) with the geometry types found.
//!
//! The class counts come from [`Engine::dataset_statistics`]; everything else is read from at
//! most [`ProfileOptions::sample`] instances per class, reading at most [`MAX_LINKS_PER_NODE`]
//! links of each node (so counts on a node with more are a lower bound), so a profile costs
//! about the same on a large dataset as on a small one. It stops when the engine's
//! cancellation token is cancelled. On the tripletrail store it is kept until the data changes.

mod follow;

use crate::{Engine, Error, ReadableGraphs, RowRules};
use follow::{Follow, Nodes, Umbrella, Whole};
use oxigraph::model::vocab::{rdf, rdfs};
use oxigraph::model::{
    GraphName, GraphNameRef, Literal, NamedNode, NamedNodeRef, NamedOrBlankNode,
    NamedOrBlankNodeRef, Quad, Term, TermRef,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tripletrail_store::{Dataset, GraphSelector, Kind, Snapshot, TermId};

const GEO: &str = "http://www.opengis.net/ont/geosparql#";
/// Literal datatypes that hold a geometry.
const GEOMETRY_DATATYPES: [&str; 5] = [
    "wktLiteral",
    "geoJSONLiteral",
    "gmlLiteral",
    "kmlLiteral",
    "dggsLiteral",
];
/// Properties read as an entity's label, best first.
pub const LABEL_PROPERTIES: [&str; 8] = [
    "http://www.w3.org/2004/02/skos/core#prefLabel",
    "http://www.w3.org/2000/01/rdf-schema#label",
    "https://schema.org/name",
    "http://schema.org/name",
    "http://purl.org/dc/terms/title",
    "http://purl.org/dc/elements/1.1/title",
    "http://xmlns.com/foaf/0.1/name",
    "http://www.w3.org/2004/02/skos/core#altLabel",
];
/// The longest link path searched for a geometry, the geometry property included.
pub const MAX_HOPS: usize = 4;
/// Distinct values kept per property: up to this many, the values are listed (a code list).
pub const MAX_LISTED_VALUES: usize = 20;
/// Objects of one property whose classes are looked up, per class.
pub(crate) const CLASS_LOOKUPS: usize = 200;
/// Types read of one of those objects. Under a kept OWL 2 RL entailment a node has its class's
/// superclasses and `owl:Thing` as types too.
const MAX_TYPES: usize = 64;
/// Nodes visited per instance while searching for geometry paths.
const PATH_NODES: usize = 200;
/// Objects followed per property and node while searching for geometry paths.
const PATH_FANOUT: usize = 2;
/// Links read per node: a hub (a code-list or dataset node with millions of triples) costs no
/// more than this, and the counts of its properties are a lower bound.
pub const MAX_LINKS_PER_NODE: usize = 4096;
/// Instances of a class read one by one to confirm that a property has one value on each
/// (#1293), on a store without ids to scan (Oxigraph): past this, none is confirmed.
pub const MAX_COUNT_CHECKS: u64 = 100_000;
/// A candidate property with more quads than this many per instance of the class is checked
/// with a lookup per instance rather than a read of all its quads (#1293).
const SCAN_FACTOR: u64 = 4;
/// A literal longer than this (in bytes) among the values makes a property no code list.
const MAX_LISTED_LENGTH: usize = 256;

/// How much of the dataset a profile reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProfileOptions {
    /// Instances read per class.
    pub sample: usize,
    /// Of those, the instances whose links are followed to find geometry paths.
    pub path_sample: usize,
    /// Classes profiled, most instances first.
    pub max_classes: usize,
}

impl Default for ProfileOptions {
    fn default() -> Self {
        Self {
            sample: 200,
            path_sample: 20,
            max_classes: 500,
        }
    }
}

/// What [`Engine::dataset_profile`] returns.
#[derive(Clone, Debug, Default)]
pub struct DatasetProfile {
    /// The version of the data it describes (on the tripletrail store).
    pub generation: Option<u64>,
    pub options: ProfileOptions,
    /// Classes with instances, most first.
    pub classes: Vec<ClassProfile>,
    /// Classes in the dataset, beyond `max_classes` too.
    pub classes_total: usize,
}

#[derive(Clone, Debug)]
pub struct ClassProfile {
    pub class: NamedNode,
    /// The class's own label in the data, if any.
    pub label: Option<String>,
    /// `rdfs:subClassOf` of the class in the data.
    pub superclasses: Vec<NamedNode>,
    pub instances: u64,
    /// Instances read.
    pub sampled: u64,
    /// Properties of the sampled instances, the most used first.
    pub properties: Vec<PropertyProfile>,
    /// The label properties the sampled instances use ([`LABEL_PROPERTIES`] order).
    pub label_properties: Vec<NamedNode>,
    /// Paths to a geometry, the most used first.
    pub geometries: Vec<GeometryPath>,
    /// Every instance of the class, read in full and not only the sample, also has another
    /// type, and every such other type has fewer instances: an umbrella over narrower classes
    /// (RINF's `era:InfrastructureElement` over operational points, tracks and sections).
    pub umbrella: bool,
    /// A class of GeoSPARQL or Simple Features (`geo:Geometry`, `sf:Point`…) whose every
    /// instance is the geometry of another resource: the object of `geo:hasGeometry`
    /// or a property like it (#1815). Its instances are parts of features, not features.
    pub geometry_nodes: bool,
}

/// GeoSPARQL's properties from a feature to its geometry (`defaultGeometry` is 1.0's name).
const GEOMETRY_LINKS: [&str; 5] = [
    "hasGeometry",
    "hasDefaultGeometry",
    "defaultGeometry",
    "hasCentroid",
    "hasBoundingBox",
];

/// Whether `class` is one of GeoSPARQL's or Simple Features' own (`geo:Geometry`, `sf:Point`…).
pub(crate) fn is_geometry_class(class: &NamedNode) -> bool {
    [GEO, "http://www.opengis.net/ont/sf#"]
        .iter()
        .any(|ns| class.as_str().starts_with(ns))
}

#[derive(Clone, Debug)]
pub struct PropertyProfile {
    pub property: NamedNode,
    /// The property's own label in the data, if any.
    pub label: Option<String>,
    /// Sampled instances with at least one value.
    pub instances: u64,
    /// Values on the sampled instances.
    pub values: u64,
    /// Fewest and most values on one sampled instance (0 when some have none).
    pub min_count: u64,
    pub max_count: u64,
    /// Most values on one instance of the whole class, when known: the sample's when it read
    /// every instance; else 1 when every instance was read for a property with at most one
    /// value in the sample and none had two (#1293). `None` when not known.
    pub max_count_all: Option<u64>,
    pub iris: u64,
    pub blank_nodes: u64,
    pub literals: u64,
    /// Literal datatypes, the most used first.
    pub datatypes: Vec<(NamedNode, u64)>,
    /// Language tags of language-tagged strings, the most used first.
    pub languages: Vec<(String, u64)>,
    /// Classes of the IRI and blank node values (of up to 200 looked up), the most used first.
    pub classes: Vec<(NamedNode, u64)>,
    /// Every distinct value, when there are at most [`MAX_LISTED_VALUES`], each is used twice
    /// on average in the sample and no literal is longer than 256 bytes (a code list). In a
    /// class larger than the sample, the values of the other instances too (#2421), unless
    /// `distinct_values_all` says otherwise.
    pub distinct_values: Option<Vec<Term>>,
    /// Whether `distinct_values` holds the values of every instance of the class, not only
    /// those of the sample.
    pub distinct_values_all: bool,
    /// Every value read is in the graph of the kept entailment ([`Engine::set_entailment`]) and
    /// in no other: the property follows from others (#1773).
    pub inferred: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeometryPath {
    /// The properties from an instance to the geometry literal.
    pub path: Vec<NamedNode>,
    pub datatype: NamedNode,
    /// Path-searched instances that reach a geometry by this path.
    pub instances: u64,
    /// Geometry types (`POINT`, `LINESTRING`…), the most found first.
    pub types: Vec<(String, u64)>,
}

/// A kept profile: the generation and options it was computed for.
type Kept = (u64, ProfileOptions, Arc<DatasetProfile>);

/// What a profile is made for: the data's generation, the options, and the fingerprint of
/// the readable graphs and row rules (none for the whole dataset).
type Making = (u64, ProfileOptions, Option<u64>);

/// Profiles kept: the whole dataset's, and those of sets of readable graphs (#203).
#[derive(Default)]
pub(crate) struct Cache {
    all: Mutex<Option<Kept>>,
    /// By the graphs' fingerprint, at most [`VIEWS_KEPT`].
    views: Mutex<HashMap<u64, Kept>>,
    /// What the profiles of `views` under row rules read whole classes for, to follow the
    /// next write from, by the same fingerprint (enterprise#360).
    wholes: Mutex<HashMap<u64, (u64, Arc<Whole>)>>,
    /// The profiles being made again on a thread after a write (#1539), by options and
    /// fingerprint: one at a time each.
    refreshing: Mutex<std::collections::HashSet<(ProfileOptions, Option<u64>)>>,
    /// The profiles being made, each by one caller (#1468): another caller who asks for the
    /// same one waits on its lock for it rather than making it a second time beside it.
    making: Mutex<HashMap<Making, Arc<Mutex<()>>>>,
    /// Profiles made (not answered from those kept), for tests.
    made: std::sync::atomic::AtomicU64,
    /// Those of them that followed a write from the one before (enterprise#360), for tests.
    followed: std::sync::atomic::AtomicU64,
    /// The shapes the data holds (#1482), kept by the same rules.
    pub(crate) data_shapes: crate::data_shapes::Cache,
}

/// Profiles of sets of readable graphs kept.
const VIEWS_KEPT: usize = 16;

/// A profile being made (#1468): taken off [`Cache::making`] when its maker is done, whether
/// it kept one or not.
struct Listed<'a> {
    cache: &'a Cache,
    key: Making,
    turn: Arc<Mutex<()>>,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        let mut making = lock(&self.cache.making);
        if making
            .get(&self.key)
            .is_some_and(|t| Arc::ptr_eq(t, &self.turn))
        {
            making.remove(&self.key);
        }
    }
}

/// The most classes counted on ids for a view under row rules; past it they are read as
/// terms.
const MAX_COUNTED_CLASSES: usize = 1 << 20;

impl Engine {
    /// The dataset's profile. On the tripletrail store it is kept until the data changes (or
    /// other options are asked for).
    pub fn dataset_profile(&self, options: ProfileOptions) -> Result<Arc<DatasetProfile>, Error> {
        self.dataset_profile_in(options, None)
    }

    /// The profile of the `readable` graphs only (#203), or of the whole dataset without: what
    /// a caller who may read only those graphs is told the data holds. The class counts then
    /// come from reading the `rdf:type` quads of those graphs, and every link read is one of
    /// theirs. Kept as [`Engine::dataset_profile`] is, per set of graphs.
    pub fn dataset_profile_in(
        &self,
        options: ProfileOptions,
        readable: Option<&ReadableGraphs>,
    ) -> Result<Arc<DatasetProfile>, Error> {
        self.dataset_profile_of(options, readable, None)
    }

    /// How many profiles were made, not answered from those kept. For tests.
    #[doc(hidden)]
    pub fn dataset_profiles_made(&self) -> u64 {
        self.profile.made.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// How many profiles were brought up to date from the one before a write. For tests.
    #[doc(hidden)]
    pub fn dataset_profiles_followed(&self) -> u64 {
        (self.profile.followed).load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The profile [`Engine::dataset_profile_of`] gives, when one is kept for these options,
    /// graphs and rules, without waiting for a write since (#1539): for pages, which would
    /// otherwise make the whole profile again after every write of a dataset written to often.
    /// One kept from before a write answers at once, and a new one is made on a thread, one
    /// at a time per options and view, once the store has had no write for `quiet` (or after
    /// ten such periods, under writes that never stop), within `timeout` from when it starts
    /// making it; the callers after it get the new one. The thread lets the dataset go when
    /// it holds the last clone of the engine (the dataset was closed or deleted), checked
    /// every tenth of `quiet` while it waits. `None` when none is kept: the caller makes it,
    /// with [`Engine::dataset_profile_of`].
    pub fn dataset_profile_kept(
        &self,
        options: ProfileOptions,
        readable: Option<&ReadableGraphs>,
        rows: Option<&RowRules>,
        quiet: std::time::Duration,
        timeout: Option<std::time::Duration>,
    ) -> Option<Arc<DatasetProfile>> {
        // Under row rules the profile is of a view, whose generation only making it tells:
        // those callers keep [`Engine::dataset_profile_of`].
        let (Dataset::TripleTrail(store), None) = (self.store(), rows) else {
            return None;
        };
        let fingerprint = fingerprint(readable, rows);
        let found = match fingerprint {
            None => lock(&self.profile.all).clone(),
            Some(f) => lock(&self.profile.views).get(&f).cloned(),
        };
        let (generation, _, profile) = found.filter(|k| k.1 == options)?;
        if generation == store.generation() {
            return Some(profile);
        }
        let key = (options, fingerprint);
        if !lock(&self.profile.refreshing).insert(key) {
            return Some(profile);
        }
        // Without its own cancellation: the request's would stop the refresh with the page.
        let engine = Self {
            cancellation: None,
            ..self.clone()
        };
        let readable = readable.cloned();
        let spawned = std::thread::Builder::new()
            .name("profile-refresh".to_owned())
            .spawn(move || engine.refresh_profile(key, readable.as_ref(), quiet, timeout));
        if spawned.is_err() {
            lock(&self.profile.refreshing).remove(&key);
        }
        Some(profile)
    }

    /// The thread of [`Engine::dataset_profile_kept`]: waits for the writes to stop, then
    /// makes the profile under `timeout`.
    fn refresh_profile(
        self,
        key: (ProfileOptions, Option<u64>),
        readable: Option<&ReadableGraphs>,
        quiet: std::time::Duration,
        timeout: Option<std::time::Duration>,
    ) {
        // Done, failed or panicked, the refresh is over: a key left behind would keep the next
        // write's refresh from starting.
        struct Over(Arc<Cache>, (ProfileOptions, Option<u64>));
        impl Drop for Over {
            fn drop(&mut self) {
                lock(&self.0.refreshing).remove(&self.1);
            }
        }
        let _over = Over(Arc::clone(&self.profile), key);
        let Dataset::TripleTrail(store) = self.store() else {
            return;
        };
        // This thread holds the last clone of the engine (`_saves` is shared by the clones):
        // the dataset is closed or deleted, as for the spatial index's retries.
        let alone = || Arc::strong_count(&self._saves) == 1;
        let step = (quiet / 10).max(std::time::Duration::from_millis(1));
        let mut seen = store.generation();
        'periods: for _ in 0..QUIET_PERIODS_AT_MOST {
            let mut waited = std::time::Duration::ZERO;
            while waited < quiet {
                std::thread::sleep(step);
                waited += step;
                if alone() {
                    return;
                }
            }
            let now = store.generation();
            if now == seen {
                break 'periods;
            }
            seen = now;
        }
        if alone() {
            return;
        }
        let (engine, token) = self.with_child_cancellation();
        // The timeout runs from here, not from the page that asked: the wait would eat it.
        let (done, over) = std::sync::mpsc::channel::<()>();
        if let Some(timeout) = timeout {
            let token = token.clone();
            let _ = std::thread::Builder::new()
                .name("profile-refresh-timeout".to_owned())
                .spawn(move || {
                    if over.recv_timeout(timeout) == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    {
                        token.cancel();
                    }
                });
        }
        let _ = engine.dataset_profile_of(key.0, readable, None);
        drop(done);
    }

    /// The profile of what `rows` lets a caller see (#202) of the `readable` graphs (all
    /// without): read from one view of the store without the quads the rules hide, so no
    /// hidden class, property or count shows. Kept per graphs and rules.
    pub fn dataset_profile_of(
        &self,
        options: ProfileOptions,
        readable: Option<&ReadableGraphs>,
        rows: Option<&RowRules>,
    ) -> Result<Arc<DatasetProfile>, Error> {
        let view = rows.map(|rules| self.row_view(rules)).transpose()?;
        let generation = match (&view, self.store()) {
            (Some(view), _) => view.generation(),
            (None, Dataset::TripleTrail(store)) => Some(store.generation()),
            (None, Dataset::Oxigraph(_)) => None,
        };
        let fingerprint = fingerprint(readable, rows);
        let kept = |k: &Kept| (Some(k.0) == generation && k.1 == options).then(|| Arc::clone(&k.2));
        let hit = || match fingerprint {
            None => lock(&self.profile.all).as_ref().and_then(kept),
            Some(f) => lock(&self.profile.views).get(&f).and_then(kept),
        };
        // One caller makes a profile at a time (#1468): after a start, the first class list
        // and the map's warm-up both ask for the dataset's at once. A second caller waits for
        // the first, then finds it kept; when the first did not keep one (it failed, or was
        // cancelled), the second makes it itself.
        let mut turn = None;
        if let Some(generation) = generation {
            if let Some(profile) = hit() {
                return Ok(profile);
            }
            let key = (generation, options, fingerprint);
            turn = Some((
                key,
                Arc::clone(lock(&self.profile.making).entry(key).or_default()),
            ));
        }
        // Declared in this order, the turn is given up before it is taken off the list.
        let _listed = turn.as_ref().map(|(key, t)| Listed {
            cache: &self.profile,
            key: *key,
            turn: Arc::clone(t),
        });
        let _turn = turn.as_ref().map(|(_, t)| lock(t));
        if turn.is_some()
            && let Some(profile) = hit()
        {
            return Ok(profile);
        }
        self.profile
            .made
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let classes_in = match (readable, &view) {
            (None, None) => self.dataset_statistics()?.classes.clone(),
            (readable, view) => self.classes_in(readable, view.as_ref())?,
        };
        let mut profiler = Profiler {
            store: self.store(),
            view: view.as_ref(),
            engine: self,
            readable,
            types: HashMap::new(),
            counts: classes_in.iter().cloned().collect(),
            entailed: self.kept_entailment().map(|(graph, _)| graph),
            follow: view.as_ref().and_then(|view| {
                let before = lock(&self.profile.wholes).get(&fingerprint?).cloned();
                Some(Follow::new(self.store(), view, before))
            }),
        };
        if profiler.follow.as_ref().is_some_and(Follow::follows) {
            (self.profile.followed).fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let mut classes = Vec::new();
        for (class, instances) in classes_in.iter().take(options.max_classes) {
            classes.push(profiler.class(class, *instances, options)?);
        }
        let profile = Arc::new(DatasetProfile {
            generation,
            options,
            classes,
            classes_total: classes_in.len(),
        });
        if let Some(generation) = generation {
            if let (Some(f), Some(follow)) = (fingerprint, profiler.follow.take()) {
                let mut wholes = lock(&self.profile.wholes);
                if wholes.len() >= VIEWS_KEPT && !wholes.contains_key(&f) {
                    wholes.clear();
                }
                wholes.insert(f, (generation, Arc::new(follow.done())));
            }
            let entry = (generation, options, Arc::clone(&profile));
            match fingerprint {
                None => *lock(&self.profile.all) = Some(entry),
                Some(f) => {
                    let mut views = lock(&self.profile.views);
                    if views.len() >= VIEWS_KEPT && !views.contains_key(&f) {
                        views.clear();
                    }
                    views.insert(f, entry);
                }
            }
        }
        Ok(profile)
    }

    /// Instances (distinct subjects) per class in the `readable` graphs (all without), most
    /// first; from `view` when given (#202).
    fn classes_in(
        &self,
        readable: Option<&ReadableGraphs>,
        view: Option<&Snapshot>,
    ) -> Result<Vec<(NamedNode, u64)>, Error> {
        // Through row rules the view's `rdf:type` quads are counted by class on ids (#889),
        // rather than each read as terms (2 to 4 s for a million instances).
        if let Some(view) = view {
            let counts = match readable {
                None => view.class_counts(MAX_COUNTED_CLASSES, &|| self.is_cancelled()),
                Some(_) => None,
            };
            let counts = match counts {
                Some(counts) => counts,
                None => self.subjects_per_class(readable, view)?,
            };
            self.check_cancelled()?;
            let mut classes = Vec::with_capacity(counts.len());
            for (class, n) in counts {
                if let Term::NamedNode(class) = view
                    .term(class)
                    .map_err(tripletrail_store::DatasetError::from)?
                {
                    classes.push((class, n));
                }
            }
            classes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            return Ok(classes);
        }
        let graphs: Vec<Option<GraphNameRef<'_>>> = match readable {
            None => vec![None],
            Some(readable) => readable
                .named
                .iter()
                .map(|n| Some(GraphNameRef::NamedNode(n.as_ref())))
                .chain(
                    readable
                        .default_graph
                        .then_some(Some(GraphNameRef::DefaultGraph)),
                )
                .collect(),
        };
        let mut instances: HashMap<NamedNode, HashSet<NamedOrBlankNode>> = HashMap::new();
        for graph in graphs {
            let quads = self
                .store()
                .quads_for_pattern(None, Some(rdf::TYPE), None, graph)
                .map(|q| q.map_err(Error::from));
            for (i, q) in quads.enumerate() {
                if i % 4096 == 0 && self.is_cancelled() {
                    return Err(cancelled());
                }
                let q = q?;
                if let Term::NamedNode(class) = q.object {
                    instances.entry(class).or_default().insert(q.subject);
                }
            }
        }
        let mut classes: Vec<(NamedNode, u64)> = instances
            .into_iter()
            .map(|(c, s)| (c, s.len() as u64))
            .collect();
        classes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(classes)
    }

    /// The distinct subjects of each class in the `readable` graphs (all without) of `view`:
    /// its `rdf:type` quads read as ids, in the order of class and subject, so that one typed
    /// in several graphs counts once.
    fn subjects_per_class(
        &self,
        readable: Option<&ReadableGraphs>,
        view: &Snapshot,
    ) -> Result<Vec<(TermId, u64)>, Error> {
        let Some(rdf_type) = view.term_id(rdf::TYPE.into()) else {
            return Ok(Vec::new());
        };
        let graphs = readable.map(|r| graph_ids(view, r));
        let mut counts: Vec<(TermId, u64)> = Vec::new();
        let mut last = None;
        for (i, [s, _, class, g]) in view
            .quad_ids_sorted(None, Some(rdf_type), None, GraphSelector::All, 2)
            .enumerate()
        {
            if i % 65_536 == 0 && self.is_cancelled() {
                return Err(cancelled());
            }
            if last == Some((class, s)) || graphs.as_ref().is_some_and(|r| !r.contains(&g)) {
                continue;
            }
            last = Some((class, s));
            match counts.last_mut() {
                Some((c, n)) if *c == class => *n += 1,
                _ => counts.push((class, 1)),
            }
        }
        Ok(counts)
    }
}

/// The ids of the `readable` graphs in `view`.
fn graph_ids(view: &Snapshot, readable: &ReadableGraphs) -> HashSet<TermId> {
    let named = readable.named.iter();
    named
        .filter_map(|n| view.term_id(TermRef::from(n.as_ref())))
        .chain(readable.default_graph.then_some(TermId::DEFAULT_GRAPH))
        .collect()
}

/// The fingerprint of the readable graphs and row rules a profile is made for (none for the
/// whole dataset).
fn fingerprint(readable: Option<&ReadableGraphs>, rows: Option<&RowRules>) -> Option<u64> {
    match (readable, rows) {
        (None, None) => None,
        (r, rows) => {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            r.map(ReadableGraphs::fingerprint).hash(&mut hasher);
            rows.map(RowRules::fingerprint).hash(&mut hasher);
            Some(hasher.finish())
        }
    }
}

/// How long a profile made again after writes (#1539) waits at most for the data to be quiet,
/// in quiet periods: under writes that never stop, it is made at this pace instead.
const QUIET_PERIODS_AT_MOST: u32 = 10;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The `(predicate, object)` pairs of a node.
type Links = Vec<(NamedNode, Term)>;

struct Profiler<'a> {
    store: &'a Dataset,
    /// The view without what row rules hide (#202), read instead of the store when given.
    view: Option<&'a Snapshot>,
    engine: &'a Engine,
    /// The graphs read, all without.
    readable: Option<&'a ReadableGraphs>,
    /// The classes of nodes looked up so far.
    types: HashMap<Term, Vec<NamedNode>>,
    /// Instances per class in the graphs read.
    counts: HashMap<NamedNode, u64>,
    /// The graph that keeps the entailment, if any.
    entailed: Option<NamedNode>,
    /// Under row rules, what the last profile found in whole classes, and this one.
    follow: Option<Follow>,
}

/// The values of a property that may be a code list.
enum CodeList {
    Values(HashSet<Term>),
    /// Too many values, or one too long: not a code list.
    None,
}

impl CodeList {
    fn add(&mut self, value: Term) {
        if let Self::Values(values) = self {
            let long = matches!(&value, Term::Literal(l) if l.value().len() > MAX_LISTED_LENGTH);
            values.insert(value);
            if long || values.len() > MAX_LISTED_VALUES {
                *self = Self::None;
            }
        }
    }
}

#[derive(Default)]
struct PropertyCounts {
    instances: u64,
    values: u64,
    min: Option<u64>,
    max: u64,
    iris: u64,
    blank_nodes: u64,
    literals: u64,
    datatypes: HashMap<NamedNode, u64>,
    languages: HashMap<String, u64>,
    classes: HashMap<NamedNode, u64>,
    lookups: usize,
    distinct: Option<HashSet<Term>>,
}

#[derive(Default)]
struct PathCounts {
    instances: u64,
    types: HashMap<String, u64>,
}

fn cancelled() -> Error {
    oxigraph::sparql::QueryEvaluationError::Cancelled.into()
}

fn ranked<K: Ord + Clone>(counts: HashMap<K, u64>) -> Vec<(K, u64)> {
    let mut v: Vec<(K, u64)> = counts.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

fn is_geometry(datatype: NamedNodeRef<'_>) -> bool {
    datatype
        .as_str()
        .strip_prefix(GEO)
        .is_some_and(|local| GEOMETRY_DATATYPES.contains(&local))
}

/// The geometry type of a geometry literal: `POINT`, `LINESTRING`… (empty when unknown).
pub fn geometry_type(literal: &Literal) -> String {
    let value = literal.value().trim_start();
    if literal.datatype().as_str().ends_with("#geoJSONLiteral") {
        // The first "type" member: the geometry's (or the feature's) type.
        let after = value.split_once("\"type\"").map(|(_, rest)| rest);
        let name = after
            .and_then(|rest| rest.split_once('"'))
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(name, _)| name.to_ascii_uppercase());
        return name.unwrap_or_default();
    }
    if literal.datatype().as_str().ends_with("#wktLiteral") {
        let value = match value.strip_prefix('<') {
            Some(rest) => rest.split_once('>').map_or("", |(_, w)| w).trim_start(),
            None => value,
        };
        return value
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .collect::<String>()
            .to_ascii_uppercase();
    }
    String::new()
}

impl Profiler<'_> {
    /// The quads matching a pattern in the graphs read.
    fn quads(
        &self,
        subject: Option<NamedOrBlankNodeRef<'_>>,
        predicate: Option<NamedNodeRef<'_>>,
        object: Option<TermRef<'_>>,
    ) -> impl Iterator<Item = Result<Quad, tripletrail_store::DatasetError>> + use<'_> {
        let readable = self.readable;
        let quads: Box<dyn Iterator<Item = Result<Quad, tripletrail_store::DatasetError>>> =
            match self.view {
                Some(view) => Box::new(
                    view.quads_for_pattern(subject, predicate, object, None)
                        .map(Ok),
                ),
                None => Box::new(
                    self.store
                        .quads_for_pattern(subject, predicate, object, None),
                ),
            };
        quads.filter(move |q| match (q, readable) {
            (Ok(q), Some(r)) => r.contains(q.graph_name.as_ref()),
            _ => true,
        })
    }

    fn check(&self) -> Result<(), Error> {
        if self.engine.is_cancelled() {
            Err(cancelled())
        } else {
            Ok(())
        }
    }

    /// The `(predicate, object)` pairs of a node, each once (a triple in several graphs).
    /// The predicates with a triple outside the graph of the kept entailment join `asserted`.
    fn outgoing(
        &self,
        node: &NamedOrBlankNode,
        asserted: &mut HashSet<NamedNode>,
    ) -> Result<Links, Error> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for q in self.quads(Some(node.as_ref()), None, None) {
            let q = q?;
            let kept = matches!((&q.graph_name, &self.entailed), (GraphName::NamedNode(g), Some(e)) if g == e);
            if !kept && !asserted.contains(&q.predicate) {
                asserted.insert(q.predicate.clone());
            }
            if seen.insert((q.predicate.clone(), q.object.clone())) {
                out.push((q.predicate, q.object));
                if out.len() >= MAX_LINKS_PER_NODE {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// A label of `iri` in the data: an untagged or English one first.
    fn label_of(&self, iri: &NamedNode) -> Result<Option<String>, Error> {
        let mut best: Option<(u8, String)> = None;
        for p in LABEL_PROPERTIES.iter().take(2) {
            let p = NamedNode::new_unchecked(*p);
            for q in self
                .quads(Some(iri.as_ref().into()), Some(p.as_ref()), None)
                .take(16)
            {
                if let Term::Literal(l) = q?.object {
                    let rank = match l.language() {
                        None => 0,
                        Some(lang) if lang.starts_with("en") => 1,
                        Some(_) => 2,
                    };
                    if best.as_ref().is_none_or(|(r, _)| rank < *r) {
                        best = Some((rank, l.value().to_owned()));
                    }
                }
            }
            if best.is_some() {
                break;
            }
        }
        Ok(best.map(|(_, l)| l))
    }

    fn types_of(&mut self, node: &Term) -> Result<Vec<NamedNode>, Error> {
        if let Some(t) = self.types.get(node) {
            return Ok(t.clone());
        }
        let subject = match node {
            Term::NamedNode(n) => NamedOrBlankNode::from(n.clone()),
            Term::BlankNode(b) => NamedOrBlankNode::from(b.clone()),
            _ => return Ok(Vec::new()),
        };
        let mut types = Vec::new();
        for q in self
            .quads(Some(subject.as_ref()), Some(rdf::TYPE), None)
            .take(MAX_TYPES)
        {
            if let Term::NamedNode(c) = q?.object
                && !types.contains(&c)
            {
                types.push(c);
            }
        }
        if self.types.len() < 100_000 {
            self.types.insert(node.clone(), types.clone());
        }
        Ok(types)
    }

    fn class(
        &mut self,
        class: &NamedNode,
        instances: u64,
        options: ProfileOptions,
    ) -> Result<ClassProfile, Error> {
        self.check()?;
        let mut sample: Vec<NamedOrBlankNode> = Vec::new();
        let mut seen = HashSet::new();
        for q in self.quads(None, Some(rdf::TYPE), Some(TermRef::from(class.as_ref()))) {
            let s = q?.subject;
            if seen.insert(s.clone()) {
                sample.push(s);
                if sample.len() >= options.sample {
                    break;
                }
            }
        }
        let mut props: BTreeMap<NamedNode, PropertyCounts> = BTreeMap::new();
        let mut asserted: HashSet<NamedNode> = HashSet::new();
        let mut paths: BTreeMap<(Vec<NamedNode>, NamedNode), PathCounts> = BTreeMap::new();
        for (i, s) in sample.iter().enumerate() {
            if i % 32 == 0 {
                self.check()?;
            }
            let pairs = self.outgoing(s, &mut asserted)?;
            let mut per_instance: HashMap<&NamedNode, u64> = HashMap::new();
            for (p, o) in &pairs {
                *per_instance.entry(p).or_default() += 1;
                let c = props.entry(p.clone()).or_insert_with(|| PropertyCounts {
                    distinct: Some(HashSet::new()),
                    ..PropertyCounts::default()
                });
                c.values += 1;
                match o {
                    Term::NamedNode(_) => c.iris += 1,
                    Term::BlankNode(_) => c.blank_nodes += 1,
                    Term::Literal(l) => {
                        c.literals += 1;
                        *c.datatypes.entry(l.datatype().into_owned()).or_default() += 1;
                        if let Some(lang) = l.language() {
                            *c.languages
                                .entry(crate::language::format_language_tag(lang).into_owned())
                                .or_default() += 1;
                        }
                    }
                    #[allow(unreachable_patterns)]
                    _ => {}
                }
                if let Some(d) = &mut c.distinct {
                    let long = matches!(o, Term::Literal(l) if l.value().len() > MAX_LISTED_LENGTH);
                    d.insert(o.clone());
                    if d.len() > MAX_LISTED_VALUES || long {
                        c.distinct = None;
                    }
                }
                let lookup = matches!(o, Term::NamedNode(_) | Term::BlankNode(_))
                    && *p != rdf::TYPE
                    && c.lookups < CLASS_LOOKUPS;
                if lookup {
                    c.lookups += 1;
                    let types = self.types_of(o)?;
                    if let Some(c) = props.get_mut(p) {
                        for t in types {
                            *c.classes.entry(t).or_default() += 1;
                        }
                    }
                }
            }
            for (p, n) in per_instance {
                let Some(c) = props.get_mut(p) else {
                    continue;
                };
                c.instances += 1;
                c.max = c.max.max(n);
                c.min = Some(c.min.map_or(n, |m| m.min(n)));
            }
            if i < options.path_sample {
                for (path, datatype, kind) in self.geometry_paths(s, pairs)? {
                    let c = paths.entry((path, datatype)).or_default();
                    c.instances += 1;
                    if !kind.is_empty() {
                        *c.types.entry(kind).or_default() += 1;
                    }
                }
            }
        }
        let sampled = sample.len() as u64;
        let mut properties: Vec<PropertyProfile> = Vec::with_capacity(props.len());
        for (property, c) in props {
            let label = self.label_of(&property)?;
            // A code list: few values, each used twice on average.
            let mut distinct_values = c
                .distinct
                .filter(|d| d.len() as u64 * 2 <= c.values)
                .map(|d| d.into_iter().collect::<Vec<_>>());
            if let Some(values) = &mut distinct_values {
                values.sort_by_key(ToString::to_string);
            }
            properties.push(PropertyProfile {
                label,
                instances: c.instances,
                values: c.values,
                // Some sampled instances without the property: none at least once.
                min_count: if c.instances < sampled {
                    0
                } else {
                    c.min.unwrap_or(0)
                },
                max_count: c.max,
                max_count_all: (sampled == instances).then_some(c.max),
                iris: c.iris,
                blank_nodes: c.blank_nodes,
                literals: c.literals,
                datatypes: ranked(c.datatypes),
                languages: ranked(c.languages),
                classes: ranked(c.classes),
                distinct_values_all: distinct_values.is_some() && sampled == instances,
                distinct_values,
                inferred: !asserted.contains(&property),
                property,
            });
        }
        properties.sort_by(|a, b| {
            b.instances
                .cmp(&a.instances)
                .then_with(|| a.property.cmp(&b.property))
        });
        let label_properties = LABEL_PROPERTIES
            .iter()
            .filter(|l| properties.iter().any(|p| p.property.as_str() == **l))
            .map(|l| NamedNode::new_unchecked(*l))
            .collect();
        let mut geometries: Vec<GeometryPath> = paths
            .into_iter()
            .map(|((path, datatype), c)| GeometryPath {
                path,
                datatype,
                instances: c.instances,
                types: ranked(c.types),
            })
            .collect();
        geometries.sort_by(|a, b| {
            b.instances
                .cmp(&a.instances)
                .then_with(|| a.path.len().cmp(&b.path.len()))
                .then_with(|| a.path.cmp(&b.path))
        });
        let superclasses = self
            .quads(Some(class.as_ref().into()), Some(rdfs::SUB_CLASS_OF), None)
            .filter_map(|q| match q {
                Ok(q) => match q.object {
                    Term::NamedNode(n) => Some(Ok(n)),
                    _ => None,
                },
                Err(e) => Some(Err(e)),
            })
            .collect::<Result<Vec<_>, _>>()?;
        // A class larger than the sample: whether the properties with one value in the sample
        // have one on every instance (#1293), so a key of a large class can still be single.
        if sampled < instances {
            let candidates: Vec<NamedNode> = properties
                .iter()
                .filter(|p| p.max_count == 1 && p.property != rdf::TYPE)
                .map(|p| p.property.clone())
                .collect();
            let single = self.single_valued(class, instances, candidates)?;
            for p in &mut properties {
                if single.contains(&p.property) {
                    p.max_count_all = Some(1);
                }
            }
        }
        let umbrella = self.umbrella(class, instances, &properties)?;
        if sampled < instances {
            self.complete_code_lists(class, instances, &mut properties)?;
        }
        Ok(ClassProfile {
            umbrella,
            geometry_nodes: self.geometry_nodes(class)?,
            class: class.clone(),
            label: self.label_of(class)?,
            superclasses,
            instances,
            sampled,
            properties,
            label_properties,
            geometries,
        })
    }

    /// Of `candidates`, the properties with at most one value (a triple in several graphs
    /// counted once) on every instance of `class` (#1293).
    ///
    /// On the tripletrail store each candidate's quads are read as ids, sorted by subject: a
    /// subject with a second, different object is looked up for the class, so the read costs
    /// one pass over the property's quads, not a lookup per instance. A property with more
    /// than [`SCAN_FACTOR`] quads per instance (one shared with larger classes) is looked up
    /// per instance instead, so the cost stays within a few reads per instance. Every graph is
    /// read, so it errs towards "more than one". Elsewhere each instance's links are read, for
    /// classes of at most [`MAX_COUNT_CHECKS`] instances.
    fn single_valued(
        &self,
        class: &NamedNode,
        instances: u64,
        mut candidates: Vec<NamedNode>,
    ) -> Result<HashSet<NamedNode>, Error> {
        if candidates.is_empty() {
            return Ok(HashSet::new());
        }
        let snapshot;
        let ids = match (self.view, self.store) {
            (Some(view), _) => Some(view),
            (None, Dataset::TripleTrail(store)) => {
                snapshot = store.snapshot();
                Some(&snapshot)
            }
            (None, _) => None,
        };
        if let Some(ids) = ids {
            let (Some(kind), Some(class_id)) = (
                ids.term_id(rdf::TYPE.into()),
                ids.term_id(class.as_ref().into()),
            ) else {
                return Ok(HashSet::new());
            };
            let has_type = |s: TermId| {
                ids.quad_ids_for_pattern(Some(s), Some(kind), Some(class_id), GraphSelector::All)
                    .next()
                    .is_some()
            };
            let has_two = |s: TermId, p: TermId| {
                let mut objects =
                    ids.quad_ids_for_pattern(Some(s), Some(p), None, GraphSelector::All);
                objects
                    .next()
                    .is_some_and(|first| objects.any(|q| q[2] != first[2]))
            };
            let keep = |p: &NamedNode, two: Option<TermId>| {
                if let Some(follow) = &self.follow {
                    follow.keep_single(class, p, two);
                }
            };
            let mut read = 0u64;
            let mut single = HashSet::new();
            // A property with far more quads than the class has instances (a label shared by
            // many classes) is asked per instance instead, so a small class never pays for a
            // read of a large property.
            let mut per_instance: Vec<(NamedNode, TermId)> = Vec::new();
            for p in candidates {
                let Some(id) = ids.term_id(p.as_ref().into()) else {
                    continue;
                };
                let followed = self
                    .follow
                    .as_ref()
                    .and_then(|f| f.single(class, &p, |s| has_two(s, id) && has_type(s)));
                if let Some(one) = followed {
                    if one {
                        single.insert(p);
                    }
                    continue;
                }
                let quads = ids.estimate_ids(None, Some(id), None, GraphSelector::All) as u64;
                if quads > instances.saturating_mul(SCAN_FACTOR) {
                    per_instance.push((p, id));
                    continue;
                }
                let mut last: Option<(TermId, TermId)> = None;
                let mut two = None;
                for [s, _, o, _] in ids.quad_ids_sorted(None, Some(id), None, GraphSelector::All, 0)
                {
                    read += 1;
                    if read.is_multiple_of(65_536) {
                        self.check()?;
                    }
                    if let Some((ls, lo)) = last
                        && ls == s
                        && lo != o
                        && has_type(s)
                    {
                        two = Some(s);
                        break;
                    }
                    last = Some((s, o));
                }
                keep(&p, two);
                if two.is_none() {
                    single.insert(p);
                }
            }
            if !per_instance.is_empty() {
                for [s, _, _, _] in
                    ids.quad_ids_for_pattern(None, Some(kind), Some(class_id), GraphSelector::All)
                {
                    read += 1;
                    if read.is_multiple_of(4096) {
                        self.check()?;
                    }
                    per_instance.retain(|(p, id)| {
                        let two = has_two(s, *id);
                        if two {
                            keep(p, Some(s));
                        }
                        !two
                    });
                    if per_instance.is_empty() {
                        break;
                    }
                }
                for (p, _) in per_instance {
                    keep(&p, None);
                    single.insert(p);
                }
            }
            return Ok(single);
        }
        if instances > MAX_COUNT_CHECKS {
            return Ok(HashSet::new());
        }
        let mut read = 0u64;
        for q in self.quads(None, Some(rdf::TYPE), Some(TermRef::from(class.as_ref()))) {
            let subject = q?.subject;
            read += 1;
            if read.is_multiple_of(4096) {
                self.check()?;
            }
            // One read of the instance's links answers every candidate left.
            let mut first: HashMap<&NamedNode, Term> = HashMap::new();
            let mut two: Vec<NamedNode> = Vec::new();
            for v in self.quads(Some(subject.as_ref()), None, None) {
                let v = v?;
                let Some(p) = candidates.iter().find(|c| **c == v.predicate) else {
                    continue;
                };
                match first.get(p) {
                    None => {
                        first.insert(p, v.object);
                    }
                    Some(f) if *f != v.object => {
                        if !two.contains(p) {
                            two.push(p.clone());
                        }
                    }
                    Some(_) => {}
                }
            }
            drop(first);
            if !two.is_empty() {
                candidates.retain(|c| !two.contains(c));
                if candidates.is_empty() {
                    break;
                }
            }
        }
        Ok(candidates.into_iter().collect())
    }

    /// Adds to the code lists of a class larger than the sample the values that only other
    /// instances have (#2421), and drops a list that turns out to be none (too many values, or
    /// a long one).
    ///
    /// On the tripletrail store the property's quads are read as ids, and only a value that is
    /// not in the list yet has its subject looked up for the class. As in
    /// [`Self::single_valued`], a property shared with much larger classes is looked up per
    /// instance instead, and elsewhere each instance is read, for classes of at most
    /// [`MAX_COUNT_CHECKS`] instances: past that the list stays the sample's.
    fn complete_code_lists(
        &self,
        class: &NamedNode,
        instances: u64,
        properties: &mut [PropertyProfile],
    ) -> Result<(), Error> {
        let mut lists: Vec<(&mut PropertyProfile, CodeList)> = properties
            .iter_mut()
            .filter(|p| p.property != rdf::TYPE)
            .filter_map(|p| {
                let values = p.distinct_values.take()?;
                Some((p, CodeList::Values(values.into_iter().collect())))
            })
            .collect();
        if lists.is_empty() {
            return Ok(());
        }
        let snapshot;
        let ids = match (self.view, self.store) {
            (Some(view), _) => Some(view),
            (None, Dataset::TripleTrail(store)) => {
                snapshot = store.snapshot();
                Some(&snapshot)
            }
            (None, _) => None,
        };
        let mut all = true;
        if let Some(ids) = ids {
            self.complete_by_ids(ids, class, instances, &mut lists)?;
        } else if instances <= MAX_COUNT_CHECKS {
            let mut read = 0u64;
            for q in self.quads(None, Some(rdf::TYPE), Some(TermRef::from(class.as_ref()))) {
                let subject = q?.subject;
                read += 1;
                if read.is_multiple_of(4096) {
                    self.check()?;
                }
                for (p, list) in &mut lists {
                    if matches!(list, CodeList::None) {
                        continue;
                    }
                    for v in self.quads(Some(subject.as_ref()), Some(p.property.as_ref()), None) {
                        list.add(v?.object);
                    }
                }
            }
        } else {
            all = false;
        }
        for (p, list) in lists {
            if let CodeList::Values(values) = list {
                let mut values: Vec<Term> = values.into_iter().collect();
                values.sort_by_key(ToString::to_string);
                p.distinct_values = Some(values);
                p.distinct_values_all = all;
            }
        }
        Ok(())
    }

    /// [`Self::complete_code_lists`] on the ids of the tripletrail store.
    fn complete_by_ids(
        &self,
        ids: &Snapshot,
        class: &NamedNode,
        instances: u64,
        lists: &mut [(&mut PropertyProfile, CodeList)],
    ) -> Result<(), Error> {
        let (Some(kind), Some(class_id)) = (
            ids.term_id(rdf::TYPE.into()),
            ids.term_id(class.as_ref().into()),
        ) else {
            return Ok(());
        };
        // The graphs the caller may read: a value of another graph is never listed.
        let graphs = self.readable.map(|r| graph_ids(ids, r));
        let readable = |graph: TermId| graphs.as_ref().is_none_or(|r| r.contains(&graph));
        let member = |s: TermId| {
            ids.quad_ids_for_pattern(Some(s), Some(kind), Some(class_id), GraphSelector::All)
                .any(|t| readable(t[3]))
        };
        let term = |o: TermId| ids.term(o).map_err(tripletrail_store::DatasetError::from);
        let keep = |p: &NamedNode, list: &CodeList, known: HashSet<TermId>| {
            if let Some(follow) = &self.follow {
                follow.keep_list(class, p, matches!(list, CodeList::Values(_)), known);
            }
        };
        let mut read = 0u64;
        let mut tick = |every: u64| {
            read += 1;
            if read.is_multiple_of(every) {
                self.check()
            } else {
                Ok(())
            }
        };
        let mut per_instance = Vec::new();
        for (p, list) in lists {
            let Some(id) = ids.term_id(p.property.as_ref().into()) else {
                continue;
            };
            if let Some(follow) = &self.follow
                && let Some(values) = follow.list(
                    class,
                    &p.property,
                    Self::list_reader(ids, id, |s, g| readable(g) && member(s)),
                )
            {
                for v in &values {
                    list.add(term(*v)?);
                }
                keep(&p.property, list, values);
                continue;
            }
            let CodeList::Values(values) = &*list else {
                continue;
            };
            let mut known: HashSet<TermId> = values
                .iter()
                .filter_map(|v| ids.term_id(v.as_ref()))
                .collect();
            let quads = ids.estimate_ids(None, Some(id), None, GraphSelector::All) as u64;
            if quads > instances.saturating_mul(SCAN_FACTOR) {
                per_instance.push((&p.property, id, known, list));
                continue;
            }
            for [s, _, o, g] in ids.quad_ids_for_pattern(None, Some(id), None, GraphSelector::All) {
                tick(65_536)?;
                if known.contains(&o) || !readable(g) || !member(s) {
                    continue;
                }
                known.insert(o);
                list.add(term(o)?);
                if matches!(list, CodeList::None) {
                    break;
                }
            }
            keep(&p.property, list, known);
        }
        if per_instance.is_empty() {
            return Ok(());
        }
        for [s, _, _, g] in
            ids.quad_ids_for_pattern(None, Some(kind), Some(class_id), GraphSelector::All)
        {
            tick(4096)?;
            if !readable(g) {
                continue;
            }
            per_instance.retain_mut(|(p, _, known, list)| {
                let listed = matches!(list, CodeList::Values(_));
                if !listed {
                    keep(p, list, std::mem::take(known));
                }
                listed
            });
            if per_instance.is_empty() {
                break;
            }
            for (_, id, known, list) in &mut per_instance {
                for [_, _, o, g] in
                    ids.quad_ids_for_pattern(Some(s), Some(*id), None, GraphSelector::All)
                {
                    if !known.contains(&o) && readable(g) {
                        known.insert(o);
                        list.add(term(o)?);
                    }
                }
            }
        }
        for (p, _, known, list) in per_instance {
            keep(p, list, known);
        }
        Ok(())
    }

    /// Whether `class` is an umbrella ([`ClassProfile::umbrella`]). The sample tells first, as
    /// it is cheap: every sampled instance has two types or more, and the other types seen are
    /// narrower. Only then are all instances read, as the sample is the first ones in store
    /// order and can miss the instances that have only this type.
    fn umbrella(
        &self,
        class: &NamedNode,
        instances: u64,
        properties: &[PropertyProfile],
    ) -> Result<bool, Error> {
        let narrower = |c: &NamedNode| self.counts.get(c).is_some_and(|&k| k < instances);
        let Some(types) = properties.iter().find(|p| p.property == rdf::TYPE) else {
            return Ok(false);
        };
        let Some(values) = types
            .distinct_values
            .as_ref()
            .filter(|_| types.min_count >= 2)
        else {
            return Ok(false);
        };
        let sampled_ok = values.iter().all(|v| match v {
            Term::NamedNode(n) => n == class || narrower(n),
            _ => false,
        });
        if !sampled_ok {
            return Ok(false);
        }
        // Whether `subject`, when it is an instance, has no other type or one not narrower.
        let fails = |subject: &NamedOrBlankNode, types: &mut HashSet<NamedNode>| {
            let (mut instance, mut other, mut wider) = (false, false, false);
            for t in self.quads(Some(subject.as_ref()), Some(rdf::TYPE), None) {
                match t?.object {
                    Term::NamedNode(n) if n == *class => instance = true,
                    Term::NamedNode(n) if narrower(&n) => {
                        other = true;
                        types.insert(n);
                    }
                    _ => wider = true,
                }
            }
            Ok::<_, Error>(instance && (wider || !other))
        };
        if let (Some(follow), Some(view)) = (&self.follow, self.view) {
            let node = |id: TermId| {
                Ok(match id.kind() {
                    Kind::Iri | Kind::Blank => match view
                        .term(id)
                        .map_err(tripletrail_store::DatasetError::from)?
                    {
                        Term::NamedNode(n) => Some(NamedOrBlankNode::from(n)),
                        Term::BlankNode(b) => Some(b.into()),
                        _ => None,
                    },
                    _ => None,
                })
            };
            if let Some(found) = follow.umbrella(class, node, narrower, fails)? {
                return Ok(found);
            }
        }
        let keep = |umbrella: Umbrella| {
            if let Some(follow) = &self.follow {
                follow.keep_umbrella(class, umbrella);
            }
        };
        let mut read = 0u64;
        let mut types = HashSet::new();
        for q in self.quads(None, Some(rdf::TYPE), Some(TermRef::from(class.as_ref()))) {
            let subject = q?.subject;
            read += 1;
            if read.is_multiple_of(4096) {
                self.check()?;
            }
            if fails(&subject, &mut types)? {
                keep(Umbrella::No(subject));
                return Ok(false);
            }
        }
        keep(Umbrella::Yes(types));
        Ok(true)
    }

    /// Whether every instance of `class` is another resource's geometry
    /// ([`ClassProfile::geometry_nodes`]), blank nodes that none holds aside. The first instance
    /// that is not ends the read.
    fn geometry_nodes(&self, class: &NamedNode) -> Result<bool, Error> {
        if !is_geometry_class(class) {
            return Ok(false);
        }
        let links = GEOMETRY_LINKS.map(|local| NamedNode::new_unchecked(format!("{GEO}{local}")));
        let taken;
        let snapshot = match (self.view, self.store) {
            (Some(view), _) => view,
            (None, Dataset::TripleTrail(store)) => {
                taken = store.snapshot();
                &taken
            }
            (None, Dataset::Oxigraph(_)) => return self.geometry_nodes_by_term(class, &links),
        };
        let id = |node: &NamedNode| snapshot.term_id(TermRef::from(node.as_ref()));
        let graphs = self.readable.map(|r| graph_ids(snapshot, r));
        let readable =
            |q: &[TermId; 4]| graphs.as_ref().is_none_or(|graphs| graphs.contains(&q[3]));
        let (Some(rdf_type), Some(class_id)) = (snapshot.term_id(rdf::TYPE.into()), id(class))
        else {
            return Ok(false);
        };
        if let Some(follow) = &self.follow {
            let link_ids: Vec<TermId> = links.iter().filter_map(id).collect();
            let of = |s, p, o| {
                snapshot
                    .quad_ids_for_pattern(s, Some(p), Some(o), GraphSelector::All)
                    .any(|q| readable(&q) && q[0] != q[2])
            };
            let found = follow.nodes(
                class,
                |node| of(Some(node), rdf_type, class_id),
                |node| link_ids.iter().any(|link| of(None, *link, node)),
            );
            if let Some(found) = found {
                return Ok(found);
            }
        }
        let keep = |nodes: Nodes| {
            if let Some(follow) = &self.follow {
                follow.keep_nodes(class, nodes);
            }
        };
        // The instances and the values of each link, all in id order, are read side by side: a
        // million geometries take a scan rather than a lookup each.
        let mut held: Vec<_> = links
            .iter()
            .filter_map(id)
            .map(|link| {
                snapshot
                    .quad_ids_sorted(None, Some(link), None, GraphSelector::All, 2)
                    .filter(|q| readable(q) && q[0] != q[2])
                    .map(|q| q[2])
                    .peekable()
            })
            .collect();
        let instances = snapshot
            .quad_ids_sorted(None, Some(rdf_type), Some(class_id), GraphSelector::All, 0)
            .filter(readable);
        let mut read = 0u64;
        let mut some_held = None;
        for [node, ..] in instances {
            read += 1;
            if read.is_multiple_of(4096) {
                self.check()?;
            }
            let is_held = held.iter_mut().any(|values| {
                while values.next_if(|v| *v < node).is_some() {}
                values.peek() == Some(&node)
            });
            if is_held {
                some_held = some_held.or(Some(node));
            }
            // A blank node is no record of any API, whoever holds it: under row rules that hide
            // some features, their geometries would be an empty class (#2065).
            if !is_held && node.kind() != Kind::Blank {
                keep(Nodes::Loose(node));
                return Ok(false);
            }
        }
        keep(Nodes::Held(some_held));
        Ok(some_held.is_some())
    }

    /// As [`Profiler::geometry_nodes`], for a store without ids to read.
    fn geometry_nodes_by_term(
        &self,
        class: &NamedNode,
        links: &[NamedNode],
    ) -> Result<bool, Error> {
        let mut read = 0u64;
        let mut some_held = false;
        for q in self.quads(None, Some(rdf::TYPE), Some(TermRef::from(class.as_ref()))) {
            let node = q?.subject;
            read += 1;
            if read.is_multiple_of(4096) {
                self.check()?;
            }
            let mut held = false;
            for q in self.quads(None, None, Some(TermRef::from(node.as_ref()))) {
                let q = q?;
                if links.contains(&q.predicate) && q.subject != node {
                    held = true;
                    break;
                }
            }
            some_held |= held;
            if !held && !node.is_blank_node() {
                return Ok(false);
            }
        }
        Ok(some_held)
    }

    /// The paths from `start` (whose outgoing pairs are `first`) to geometry literals, each
    /// path once, with the datatype and type of the first geometry found by it.
    fn geometry_paths(
        &self,
        start: &NamedOrBlankNode,
        first: Links,
    ) -> Result<Vec<(Vec<NamedNode>, NamedNode, String)>, Error> {
        let mut found: BTreeMap<Vec<NamedNode>, (NamedNode, String)> = BTreeMap::new();
        let mut visited: HashSet<NamedOrBlankNode> = HashSet::from([start.clone()]);
        let mut frontier: Vec<(Vec<NamedNode>, Links)> = vec![(Vec::new(), first)];
        while let Some((path, pairs)) = frontier.pop() {
            let mut followed: HashMap<&NamedNode, usize> = HashMap::new();
            let mut next = Vec::new();
            for (p, o) in &pairs {
                let mut here = path.clone();
                here.push(p.clone());
                match o {
                    Term::Literal(l) if is_geometry(l.datatype()) => {
                        found
                            .entry(here)
                            .or_insert_with(|| (l.datatype().into_owned(), geometry_type(l)));
                    }
                    Term::NamedNode(_) | Term::BlankNode(_)
                        if here.len() < MAX_HOPS && *p != rdf::TYPE =>
                    {
                        let n = followed.entry(p).or_default();
                        if *n >= PATH_FANOUT || visited.len() >= PATH_NODES {
                            continue;
                        }
                        *n += 1;
                        let node = match o {
                            Term::NamedNode(n) => NamedOrBlankNode::from(n.clone()),
                            Term::BlankNode(b) => NamedOrBlankNode::from(b.clone()),
                            _ => unreachable!(),
                        };
                        if visited.insert(node.clone()) {
                            next.push((here, node));
                        }
                    }
                    _ => {}
                }
            }
            for (here, node) in next {
                let pairs = self.outgoing(&node, &mut HashSet::new())?;
                frontier.push((here, pairs));
            }
        }
        Ok(found.into_iter().map(|(p, (d, t))| (p, d, t)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// After a write, a page's profile is the one kept from before, at once, and one new
    /// profile is made on a thread once the writes stop for the quiet period (#1539): then
    /// the next callers get the new one.
    #[test]
    fn a_kept_profile_answers_after_a_write_and_is_made_again_once() {
        let engine = Engine::new_tripletrail();
        engine
            .load(
                oxigraph::io::RdfFormat::Turtle,
                "<http://example.com/a> a <http://example.com/Station> .".as_bytes(),
            )
            .unwrap();
        let options = ProfileOptions::default();
        let quiet = std::time::Duration::from_millis(300);
        let made = || {
            engine
                .profile
                .made
                .load(std::sync::atomic::Ordering::Relaxed)
        };
        let classes = |p: &DatasetProfile| -> Vec<String> {
            p.classes
                .iter()
                .map(|c| c.class.as_str().to_owned())
                .collect()
        };
        let kept = || engine.dataset_profile_kept(options, None, None, quiet, None);
        assert!(kept().is_none(), "none kept yet: the caller makes it");
        engine.dataset_profile(options).unwrap();
        assert_eq!(made(), 1);
        assert_eq!(classes(&kept().unwrap()), ["http://example.com/Station"]);
        // Writes in a row, each followed by a page: the kept profile answers every time, and
        // one refresh waits for the writes to stop.
        for i in 0..5 {
            engine
                .update(&format!(
                    "INSERT DATA {{ <http://example.com/d{i}> a <http://example.com/Depot> }}"
                ))
                .unwrap();
            assert_eq!(classes(&kept().unwrap()), ["http://example.com/Station"]);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(made(), 1, "not made while the writes go on");
        let start = std::time::Instant::now();
        while !lock(&engine.profile.refreshing).is_empty() {
            assert!(start.elapsed() < std::time::Duration::from_secs(20));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(made(), 2, "made once");
        let now = classes(&kept().unwrap());
        assert!(
            now.contains(&"http://example.com/Depot".to_owned()),
            "{now:?}"
        );
        assert_eq!(made(), 2);
        // The strict profile is of the current data, made at once after a write.
        engine
            .update("INSERT DATA { <http://example.com/y> a <http://example.com/Yard> }")
            .unwrap();
        let strict = classes(&engine.dataset_profile(options).unwrap());
        assert!(
            strict.contains(&"http://example.com/Yard".to_owned()),
            "{strict:?}"
        );
    }

    /// A refresh waiting for the writes to stop lets the dataset go when the engine is
    /// dropped (#1539): within a tenth of the quiet period, as the spatial index's retries do.
    #[test]
    fn a_waiting_refresh_ends_with_the_engine() {
        let engine = Engine::new_tripletrail();
        engine
            .load(
                oxigraph::io::RdfFormat::Turtle,
                "<http://example.com/a> a <http://example.com/Station> .".as_bytes(),
            )
            .unwrap();
        let options = ProfileOptions::default();
        engine.dataset_profile(options).unwrap();
        engine
            .update("INSERT DATA { <http://example.com/d> a <http://example.com/Depot> }")
            .unwrap();
        let quiet = std::time::Duration::from_secs(5);
        assert!(
            engine
                .dataset_profile_kept(options, None, None, quiet, None)
                .is_some()
        );
        assert_eq!(lock(&engine.profile.refreshing).len(), 1);
        let saves = Arc::downgrade(&engine._saves);
        let start = std::time::Instant::now();
        drop(engine);
        while saves.strong_count() > 0 {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(2),
                "the refresh let the engine go"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A refresh makes the profile under its timeout, counted from when it starts making
    /// (#1539): one that runs out keeps nothing, and the kept profile goes on answering.
    #[test]
    fn a_refresh_past_its_timeout_keeps_the_old_profile() {
        let mut ttl = String::from("@prefix ex: <http://example.com/> .\n");
        for i in 0..40_000 {
            ttl.push_str(&format!(
                "ex:i{i} a ex:C{} ; ex:name \"thing {i}\" ; ex:next ex:i{} .\n",
                i % 40,
                (i + 1) % 40_000
            ));
        }
        let engine = Engine::new_tripletrail();
        engine
            .load(oxigraph::io::RdfFormat::Turtle, ttl.as_bytes())
            .unwrap();
        let options = ProfileOptions::default();
        let old = engine.dataset_profile(options).unwrap();
        engine
            .update("INSERT DATA { <http://example.com/d> a <http://example.com/Depot> }")
            .unwrap();
        let quiet = std::time::Duration::from_millis(20);
        let kept = engine
            .dataset_profile_kept(options, None, None, quiet, Some(std::time::Duration::ZERO))
            .unwrap();
        assert!(Arc::ptr_eq(&kept, &old));
        let start = std::time::Instant::now();
        while !lock(&engine.profile.refreshing).is_empty() {
            assert!(start.elapsed() < std::time::Duration::from_secs(20));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            engine.dataset_profiles_made(),
            2,
            "the refresh started making it"
        );
        let after = engine
            .dataset_profile_kept(options, None, None, quiet, None)
            .unwrap();
        assert!(
            Arc::ptr_eq(&after, &old),
            "cancelled: the old one is still kept"
        );
    }

    /// Callers who ask for the same profile at once make it once (#1468): the others wait
    /// for it and are given the same one; a profile of other options is made apart.
    #[test]
    fn callers_at_once_make_a_profile_once() {
        let mut ttl = String::from("@prefix ex: <http://example.com/> .\n");
        for i in 0..40_000 {
            ttl.push_str(&format!(
                "ex:i{i} a ex:C{} ; ex:name \"thing {i}\" ; ex:next ex:i{} .\n",
                i % 40,
                (i + 1) % 40_000
            ));
        }
        let engine = Engine::new_tripletrail();
        engine
            .load(oxigraph::io::RdfFormat::Turtle, ttl.as_bytes())
            .unwrap();
        let options = ProfileOptions::default();
        let made = || {
            engine
                .profile
                .made
                .load(std::sync::atomic::Ordering::Relaxed)
        };
        let start = std::sync::Barrier::new(4);
        let profiles: Vec<Arc<DatasetProfile>> = std::thread::scope(|scope| {
            let callers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        engine.dataset_profile(options).unwrap()
                    })
                })
                .collect();
            callers.into_iter().map(|c| c.join().unwrap()).collect()
        });
        assert_eq!(made(), 1);
        assert!(profiles.iter().all(|p| Arc::ptr_eq(p, &profiles[0])));
        assert_eq!(profiles[0].classes.len(), 40);
        assert!(lock(&engine.profile.making).is_empty());
        // Other options: another profile.
        let fewer = ProfileOptions {
            max_classes: 3,
            ..options
        };
        assert_eq!(engine.dataset_profile(fewer).unwrap().classes.len(), 3);
        assert_eq!(made(), 2);
    }

    #[test]
    fn geometry_types() {
        let wkt = |s: &str| {
            Literal::new_typed_literal(s, NamedNode::new_unchecked(format!("{GEO}wktLiteral")))
        };
        assert_eq!(geometry_type(&wkt("POINT(1 2)")), "POINT");
        assert_eq!(
            geometry_type(&wkt(" LineString Z (1 2 3, 4 5 6)")),
            "LINESTRING"
        );
        assert_eq!(
            geometry_type(&wkt(
                "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0,1 0,1 1,0 0))"
            )),
            "POLYGON"
        );
        let json = Literal::new_typed_literal(
            r#"{"type": "MultiPoint", "coordinates": [[1, 2]]}"#,
            NamedNode::new_unchecked(format!("{GEO}geoJSONLiteral")),
        );
        assert_eq!(geometry_type(&json), "MULTIPOINT");
    }
}
