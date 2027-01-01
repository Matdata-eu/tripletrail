//! Row rules of [sparql-guard](https://matdata-eu.github.io/sparql-guard/reference/policy-language)
//! policies (#202): `sg:visibleIf` hides the targets of a shape that do not conform to it,
//! `sg:hideProperties` hides the predicates of a shape's property paths on its targets
//! (everywhere without a target), `sg:editableIf` limits what a caller may change.
//!
//! Row-level policies are a feature of TripleTrail Enterprise (#818). This crate holds what a
//! query needs to apply them: the rules, the [`RowFilter`] the store scans with, and the cache
//! of compiled filters. Compiling and judging rules is a [`RowCompiler`], which the enterprise
//! build installs ([`install_row_compiler`]). Without one, a request under row rules is
//! refused: a policy is never enforced in part, nor ignored.

use crate::{Engine, Error, RowFilter};
use oxigraph::model::{Graph, GraphName, NamedNode, Term, TermRef};
use oxigraph::sparql::CancellationToken;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tripletrail_geo::sync::LockUnpoisoned;
use tripletrail_store::{Dataset, Snapshot};

/// `sg:requestingAgent`: the agent of the request, in `sh:hasValue`, `sh:in` and `sh:targetNode`.
pub const REQUESTING_AGENT: &str = "https://matdata.eu/ns/sparql-guard#requestingAgent";
/// The agent of an anonymous request, for `sg:requestingAgent`.
pub const ANONYMOUS: &str = "urn:sparql-guard:anonymous";

/// What a request under row rules, or a policy file with them, answers without a
/// [`RowCompiler`].
pub const NEEDS_ENTERPRISE: &str = "Row-level policies (sg:visibleIf, sg:hideProperties, sg:editableIf) need TripleTrail Enterprise";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowRule {
    /// `sg:visibleIf`: the targets of `shape` that do not conform to it are hidden, as subject
    /// and, with `references` (`sg:hideReferences`, true by default), as object.
    VisibleIf { shape: Term, references: bool },
    /// `sg:hideProperties`: the predicates of the property paths of `shape`, on its targets, or
    /// everywhere when it has none.
    HideProperties { shape: Term },
    /// `sg:editableIf` (proposed term): the caller may change only the resources that conform
    /// to `shape` among its targets (of what it sees); it hides nothing from reads.
    EditableIf { shape: Term },
}

impl RowRule {
    pub fn shape(&self) -> &Term {
        match self {
            Self::VisibleIf { shape, .. }
            | Self::HideProperties { shape }
            | Self::EditableIf { shape } => shape,
        }
    }
}

/// Whether the shapes graph mentions `sg:requestingAgent`, so its rules differ per agent.
pub fn depends_on_agent(shapes: &Graph) -> bool {
    shapes
        .iter()
        .any(|t| matches!(t.object, TermRef::NamedNode(n) if n.as_str() == REQUESTING_AGENT))
}

/// Compiles and judges row rules (#202, #818): TripleTrail Enterprise has the one implementation.
/// Every method judges over the quads of `snapshot`, which must not hide anything itself, and
/// stops with [`QueryEvaluationError::Cancelled`] once `cancelled` says so.
///
/// [`QueryEvaluationError::Cancelled`]: oxigraph::sparql::QueryEvaluationError::Cancelled
pub trait RowCompiler: Send + Sync {
    /// Refuses shapes outside the spec's SHACL subset, recursive ones, and `sg:hideProperties`
    /// paths that are not plain IRIs, so a policy is never enforced in part.
    fn check(&self, shapes: &Graph, rules: &[RowRule]) -> Result<(), String>;

    /// The filter of `rules`: what they hide.
    fn compile(
        &self,
        snapshot: &Snapshot,
        rules: &RowRules,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<RowFilter, Error>;

    /// [`RowCompiler::compile`] from the filter of the same rules on an earlier generation
    /// (`before`) and the nodes (`resources`) and `predicates` the writes since touched;
    /// `None` when the rules must be compiled anew.
    fn compile_incremental(
        &self,
        snapshot: &Snapshot,
        rules: &RowRules,
        before: &RowFilter,
        resources: &[u64],
        predicates: &[u64],
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<RowFilter>, Error>;

    /// What the `sg:visibleIf` rules hide of `resources` (term ids): the verdicts of
    /// [`RowCompiler::compile`] for those resources only (the update path, #700).
    fn judge(
        &self,
        snapshot: &Snapshot,
        rules: &RowRules,
        resources: &[u64],
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<RowFilter, Error>;

    /// What the `sg:editableIf` rules keep the caller from changing of `resources`, as hidden
    /// resources of a filter; `None` without such rules.
    fn judge_editable(
        &self,
        snapshot: &Snapshot,
        rules: &RowRules,
        resources: &[u64],
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<RowFilter>, Error>;
}

static COMPILER: OnceLock<Box<dyn RowCompiler>> = OnceLock::new();

/// Installs the compiler of row rules, once per process; a second call keeps the first one.
pub fn install_row_compiler(compiler: Box<dyn RowCompiler>) {
    let _ = COMPILER.set(compiler);
}

/// Whether this process can enforce row-level policies (a [`RowCompiler`] is installed).
pub fn row_policies_available() -> bool {
    COMPILER.get().is_some()
}

fn compiler() -> Result<&'static dyn RowCompiler, Error> {
    COMPILER
        .get()
        .map(|c| &**c)
        .ok_or_else(|| Error::Request(NEEDS_ENTERPRISE.to_owned()))
}

/// Refuses row rule shapes the installed [`RowCompiler`] cannot enforce, and every row rule
/// without one.
pub fn check_row_shapes(shapes: &Graph, rules: &[RowRule]) -> Result<(), String> {
    match COMPILER.get() {
        Some(c) => c.check(shapes, rules),
        None if rules.is_empty() => Ok(()),
        None => Err(NEEDS_ENTERPRISE.to_owned()),
    }
}

/// [`RowCompiler::judge`] of the installed compiler.
pub(crate) fn judge(
    snapshot: &Snapshot,
    rules: &RowRules,
    resources: &[u64],
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<RowFilter, Error> {
    compiler()?.judge(snapshot, rules, resources, cancelled)
}

/// [`RowCompiler::judge_editable`] of the installed compiler.
pub(crate) fn judge_editable(
    snapshot: &Snapshot,
    rules: &RowRules,
    resources: &[u64],
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<RowFilter>, Error> {
    compiler()?.judge_editable(snapshot, rules, resources, cancelled)
}

/// How long the rules may be computed in the background, in milliseconds.
static BACKGROUND_LIMIT: AtomicU64 = AtomicU64::new(30 * 60 * 1000);

fn background_limit() -> Duration {
    Duration::from_millis(BACKGROUND_LIMIT.load(Ordering::Relaxed))
}

/// Another limit than half an hour for computing row rules in the background, for tests.
#[doc(hidden)]
pub fn set_background_row_rules_limit(limit: Duration) {
    BACKGROUND_LIMIT.store(limit.as_millis() as u64, Ordering::Relaxed);
}

/// The shapes of a set of policy files (#202), read once when the files are loaded. Each gets
/// its own number, so filters compiled from older files are never taken for theirs.
#[derive(Debug)]
pub struct RowShapes {
    graph: Graph,
    id: u64,
    by_agent: bool,
}

static SHAPES: AtomicU64 = AtomicU64::new(0);

impl RowShapes {
    pub fn new(graph: Graph) -> Self {
        Self {
            by_agent: depends_on_agent(&graph),
            id: SHAPES.fetch_add(1, Ordering::Relaxed),
            graph,
        }
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// A number unique to these shapes in this process: a reload gives a new one. Anything
    /// cached from them can take it as its key.
    pub fn id(&self) -> u64 {
        self.id
    }
}

impl PartialEq for RowShapes {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for RowShapes {}

/// What [`Engine::explain_resource`] found.
#[derive(Debug, Default, Clone)]
pub struct ResourceExplained {
    pub hidden_by: Vec<Term>,
    pub hidden_properties: Vec<NamedNode>,
    pub not_editable_by: Vec<Term>,
}

/// The row rules that apply to a caller (#202): the rules of its policies, with their shapes,
/// its agent (`None`: anonymous) and the graphs it may read (`None`: every graph; a
/// [`GraphName::DefaultGraph`] for the default graph). Visibility is judged over those graphs.
#[derive(Clone, Debug)]
pub struct RowRules {
    pub shapes: Arc<RowShapes>,
    pub rules: Vec<RowRule>,
    pub agent: Option<String>,
    pub graphs: Option<Vec<GraphName>>,
}

impl RowRules {
    /// A key for what these rules hide: anything cached from a read under them (a profile,
    /// a tile) takes it as part of its key, so callers with other rules never share an entry.
    /// A reload of the shapes gives a new one.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.key().hash(&mut hasher);
        hasher.finish()
    }

    fn key(&self) -> RulesKey {
        let mut graphs = self.graphs.clone();
        if let Some(g) = &mut graphs {
            g.sort_by_key(ToString::to_string);
            g.dedup();
        }
        (
            self.shapes.id,
            self.rules.clone(),
            self.shapes
                .by_agent
                .then(|| self.agent.clone().unwrap_or_else(|| ANONYMOUS.to_owned())),
            graphs,
        )
    }
}

/// Row filters compiled from the quads of one store generation, by shapes, rules, agent (for
/// shapes that use `sg:requestingAgent`) and graphs.
#[derive(Default)]
pub(crate) struct Cache {
    generation: u64,
    filters: HashMap<CacheKey, Arc<RowFilter>>,
    /// The filters of the last earlier generation that had any: brought up to date from the
    /// writes since ([`RowCompiler::compile_incremental`]) rather than compiled anew.
    previous: Option<(u64, HashMap<CacheKey, Arc<RowFilter>>)>,
    /// The computes running, by generation and key: a request that needs the same filter
    /// waits for it rather than computing it again (enterprise #110).
    flights: HashMap<(u64, CacheKey), Arc<Flight>>,
    /// The newest filter of each key with the view it was judged on: a read under the rules
    /// is answered from it while the filter of a newer generation is computed. Each entry pins
    /// the quads of its generation in memory: until its rules are computed for a newer one
    /// (at once when a read asks for them, else when the background refresh after a write
    /// reaches them), or for at most [`READY_IDLE`] after its last read, when the next write or
    /// a full map drops it.
    ready: HashMap<CacheKey, Ready>,
    /// The rules to compute in the background, and the keys queued or being computed:
    /// `true` once asked for again while being computed.
    queue: VecDeque<RowRules>,
    queued: HashMap<CacheKey, bool>,
    /// The rules whose compute a read started and that is running (at most one per rules):
    /// `true` once a read asked again meanwhile.
    reading: HashMap<CacheKey, bool>,
    /// The rules whose background compute took longer than [`background_limit`], with when it
    /// stopped: not tried again for as long, so that it doesn't keep the cores busy for good.
    gave_up: HashMap<CacheKey, Instant>,
    /// A background compute runs.
    worker: bool,
}

/// The rules of a filter ([`RowRules::key`]), and the graph of the kept entailment that it hides.
type CacheKey = (RulesKey, Option<NamedNode>);

type RulesKey = (u64, Vec<RowRule>, Option<String>, Option<Vec<GraphName>>);

impl Cache {
    /// Whether the background compute of `key` took too long a short while ago.
    fn gave_up(&mut self, key: &CacheKey) -> bool {
        self.gave_up
            .retain(|_, at| at.elapsed() < background_limit());
        self.gave_up.contains_key(key)
    }
}

/// Filters kept per generation, at most.
const CACHED: usize = 256;

/// How long a read under row rules after a write waits for the filter of the new generation
/// before it is answered from the previous one (enterprise #110).
const ROW_WAIT: Duration = Duration::from_millis(25);

/// How long a filter no read asked for is kept, and brought up to date after writes.
const READY_IDLE: Duration = Duration::from_secs(600);

/// A compute of a filter that other requests may wait for: its filter once done, `None` when
/// it failed (each waiter then computes for itself).
#[derive(Default)]
struct Flight {
    done: Mutex<Option<Option<Arc<RowFilter>>>>,
    finished: Condvar,
}

struct Ready {
    /// The view the filter was judged on, as [`Snapshot::again`] gives it.
    view: Snapshot,
    filter: Arc<RowFilter>,
    rules: RowRules,
    /// When a read last took it.
    read: Instant,
}

/// Ends a compute of a [`Flight`] however it stops, a panic included: the waiters wake.
struct Landing<'a> {
    cache: &'a Mutex<Cache>,
    key: Option<(u64, CacheKey)>,
    flight: Arc<Flight>,
    filter: Option<Arc<RowFilter>>,
}

impl Drop for Landing<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.cache.lock_unpoisoned().flights.remove(&key);
        }
        *self.flight.done.lock_unpoisoned() = Some(self.filter.take());
        self.flight.finished.notify_all();
    }
}

impl Engine {
    /// The key the filter of `rules` is kept by.
    fn row_key(&self, rules: &RowRules) -> CacheKey {
        (rules.key(), self.rdfs_entailment())
    }

    /// Compiles row rules (#202) to a [`RowFilter`] over the store as it is now.
    pub fn compile_row_rules(&self, rules: &RowRules) -> Result<RowFilter, Error> {
        let Dataset::TripleTrail(store) = self.store() else {
            return Err(need_tripletrail());
        };
        let snapshot = store.snapshot();
        let mut filter = compiler()?.compile(&snapshot, rules, &|| self.is_cancelled())?;
        hide_triple_terms(&snapshot, rules, &mut filter);
        hide_inferred(&snapshot, rules, self.rdfs_entailment(), &mut filter);
        Ok(filter)
    }

    /// Which of `rules` keep `resource` from the caller, on the data as it is now (#202,
    /// the access explain page): the `sg:visibleIf` shapes that hide it, the properties of it
    /// that `sg:hideProperties` hides, and the `sg:editableIf` shapes that keep it from being
    /// changed. Each rule is judged on its own.
    pub fn explain_resource(
        &self,
        rules: &RowRules,
        resource: oxigraph::model::NamedNodeRef<'_>,
    ) -> Result<ResourceExplained, Error> {
        let Dataset::TripleTrail(store) = self.store() else {
            return Err(need_tripletrail());
        };
        let snapshot = store.snapshot();
        let mut out = ResourceExplained::default();
        let Some(id) = snapshot.term_id(resource.into()) else {
            return Ok(out);
        };
        let quads: Vec<_> = snapshot
            .quads_for_pattern(Some(resource.into()), None, None, None)
            .collect();
        for rule in &rules.rules {
            let single = RowRules {
                shapes: Arc::clone(&rules.shapes),
                rules: vec![match rule {
                    RowRule::EditableIf { shape } => RowRule::VisibleIf {
                        shape: shape.clone(),
                        references: false,
                    },
                    rule => rule.clone(),
                }],
                agent: rules.agent.clone(),
                graphs: rules.graphs.clone(),
            };
            let filter = compiler()?.compile(&snapshot, &single, &|| self.is_cancelled())?;
            match rule {
                RowRule::VisibleIf { shape, .. } if filter.hides_resource(id) => {
                    out.hidden_by.push(shape.clone());
                }
                RowRule::EditableIf { shape } if filter.hides_resource(id) => {
                    out.not_editable_by.push(shape.clone());
                }
                RowRule::HideProperties { .. } => {
                    // A `sg:hideProperties` filter hides predicates only.
                    for q in &quads {
                        if let Some(p) = snapshot.term_id(q.predicate.as_ref().into())
                            && filter.hides(&[id.0, p.0, u64::MAX, 0])
                            && !out.hidden_properties.contains(&q.predicate)
                        {
                            out.hidden_properties.push(q.predicate.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// A view of the store without what `rules` hide, for the readers that read the store
    /// directly rather than through a query (describe, Linked Data, …): the filter is judged
    /// on the quads of this same view, which may be those of an earlier generation while the
    /// filter of the current one is computed (see [`Engine::row_read`]).
    pub fn row_view(&self, rules: &RowRules) -> Result<Snapshot, Error> {
        let (view, filter) = self.row_read(rules)?;
        Ok(view.with_rows(Some(filter)))
    }

    /// The view a read under `rules` reads, and the filter judged on it (enterprise #110): the
    /// store as it is now when its filter is ready or becomes so within [`ROW_WAIT`]; while a
    /// longer recompute after a write runs, the view of the newest generation whose filter is
    /// ready, so that a read does not wait for a compute it can do without, nor sees what its
    /// rules hide. The compute runs once, in the background. Without a filter of any generation, the filter is computed now, once for
    /// every request that needs it at the same time.
    pub fn row_read(&self, rules: &RowRules) -> Result<(Snapshot, Arc<RowFilter>), Error> {
        let Dataset::TripleTrail(store) = self.store() else {
            return Err(need_tripletrail());
        };
        let snapshot = store.snapshot();
        let generation = snapshot.generation().unwrap_or_default();
        let key = self.row_key(rules);
        {
            let mut cache = self.spatial.row_filters.lock_unpoisoned();
            if cache.generation == generation
                && let Some(filter) = cache.filters.get(&key).cloned()
            {
                if let Some(ready) = cache.ready.get_mut(&key) {
                    ready.read = Instant::now();
                }
                return Ok((snapshot, filter));
            }
            if let Some(ready) = cache.ready.get_mut(&key) {
                ready.read = Instant::now();
                let out = (ready.view.again(), Arc::clone(&ready.filter));
                if out.0.generation() >= Some(generation) {
                    return Ok(out);
                }
                if cache.gave_up(&key) {
                    return Ok(out);
                }
                // The compute of this caller's rules for the data as it is now starts at once,
                // on a thread of its own: its staleness is about one compute of its own rules,
                // however many other rules wait for theirs, and two while writes keep coming:
                // one such compute per rules at a time, and one more after it when a read asked
                // meanwhile and the store moved on (enterprise #110).
                match cache.reading.get_mut(&key) {
                    Some(again) => *again = true,
                    None => {
                        cache.reading.insert(key.clone(), false);
                        let engine = Self {
                            cancellation: None,
                            ..self.clone()
                        };
                        let rules = rules.clone();
                        let spawned = std::thread::Builder::new()
                            .name("row-rules".to_owned())
                            .spawn(move || engine.compute_read(&rules));
                        if spawned.is_err() {
                            cache.reading.remove(&key);
                        }
                    }
                }
                drop(cache);
                // A short recompute is waited for, so that a read after a write sees it; a
                // longer one is not.
                if let Some(filter) = self.wait_briefly(generation, &key)? {
                    return Ok((snapshot, filter));
                }
                return Ok(out);
            }
        }
        let filter = self.row_filter_for(&snapshot, rules)?;
        Ok((snapshot, filter))
    }

    /// The filter of `key` for `generation` if it is ready within [`ROW_WAIT`].
    fn wait_briefly(
        &self,
        generation: u64,
        key: &CacheKey,
    ) -> Result<Option<Arc<RowFilter>>, Error> {
        let deadline = Instant::now() + ROW_WAIT;
        loop {
            let flight = {
                let cache = self.spatial.row_filters.lock_unpoisoned();
                if cache.generation == generation
                    && let Some(filter) = cache.filters.get(key)
                {
                    return Ok(Some(Arc::clone(filter)));
                }
                cache.flights.get(&(generation, key.clone())).cloned()
            };
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            match flight {
                Some(flight) => {
                    let done = flight.done.lock_unpoisoned();
                    if done.is_none() {
                        drop(
                            flight
                                .finished
                                .wait_timeout(done, deadline - now)
                                .unwrap_or_else(std::sync::PoisonError::into_inner),
                        );
                    }
                }
                // The background compute has not started yet.
                None => std::thread::sleep(Duration::from_millis(1).min(deadline - now)),
            }
            self.check_cancelled()?;
        }
    }

    /// Starts the compute of the filter of `rules` over the store as it is now, in the
    /// background (enterprise #110): a server does so for the rules it expects once it read
    /// its policies, so that the first read under them does not compute them itself.
    pub fn warm_row_rules(&self, rules: RowRules) {
        if !row_policies_available() || rules.rules.is_empty() {
            return;
        }
        let mut cache = self.spatial.row_filters.lock_unpoisoned();
        self.queue_row_rules(&mut cache, rules);
    }

    /// After a write: the filters reads asked for lately are computed again in the background,
    /// for the new generation.
    pub(crate) fn rows_written(&self) {
        let mut cache = self.spatial.row_filters.lock_unpoisoned();
        if cache.ready.is_empty() {
            return;
        }
        cache.ready.retain(|_, r| r.read.elapsed() < READY_IDLE);
        let stale: Vec<RowRules> = cache.ready.values().map(|r| r.rules.clone()).collect();
        for rules in stale {
            self.queue_row_rules(&mut cache, rules);
        }
    }

    fn queue_row_rules(&self, cache: &mut Cache, rules: RowRules) {
        let key = self.row_key(&rules);
        if cache.gave_up(&key) {
            return;
        }
        if let Some(again) = cache.queued.get_mut(&key) {
            // Waiting: it will read the store as it is then. Being computed: perhaps on data
            // older than the caller's, so once more after.
            if !cache.queue.iter().any(|r| self.row_key(r) == key) {
                *again = true;
            }
            return;
        }
        cache.queued.insert(key, false);
        cache.queue.push_back(rules);
        if cache.worker {
            return;
        }
        // Not stopped by the request that asked for it: other requests wait for it too.
        let engine = Self {
            cancellation: None,
            ..self.clone()
        };
        let spawned = std::thread::Builder::new()
            .name("row-rules".to_owned())
            .spawn(move || engine.compute_queued());
        cache.worker = spawned.is_ok();
        if !cache.worker {
            cache.queue.clear();
            cache.queued.clear();
        }
    }

    /// Runs a compute that no request waits for, for [`background_limit`] at most: a shape whose
    /// paths lead from every node to most others would keep every core busy for hours, and once
    /// more after each write. Says in the log why the rules are not ready, and by which shapes.
    fn in_background(&self, rules: &RowRules, compute: impl FnOnce(&Self) -> Result<(), Error>) {
        let token = CancellationToken::new();
        let engine = self.with_cancellation_token(token.clone());
        let limit = background_limit();
        let computed = std::thread::scope(|scope| {
            let (done, over) = std::sync::mpsc::channel::<()>();
            let token = &token;
            scope.spawn(move || {
                if over.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                    token.cancel();
                }
            });
            // Dropped once it is over, also when it panics.
            let _done = done;
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compute(&engine)))
        });
        let why = match computed {
            Ok(Ok(())) => return,
            Ok(Err(_)) if token.is_cancelled() => {
                let mut cache = self.spatial.row_filters.lock_unpoisoned();
                cache.gave_up.insert(self.row_key(rules), Instant::now());
                format!(
                    "they took more than {} seconds, and are tried again after as long. Until \
                     then, reads under them see the data as it was when they were last computed, \
                     or compute them within their own timeout. Look for a shape with a path that \
                     leads from each node to many others",
                    limit.as_secs()
                )
            }
            Ok(Err(e)) => e.to_string(),
            Err(_) => "panicked".to_owned(),
        };
        let shapes: Vec<String> = rules.rules.iter().map(|r| r.shape().to_string()).collect();
        tripletrail_geo::messages::error(format_args!(
            "tripletrail: the row rules could not be computed (shapes: {}): {why}",
            shapes.join(", ")
        ));
    }

    /// The compute a read under `rules` started: over the store as it is now, and again while a
    /// read asked during it and the store moved on.
    fn compute_read(&self, rules: &RowRules) {
        let Dataset::TripleTrail(store) = self.store() else {
            return;
        };
        let key = self.row_key(rules);
        loop {
            let snapshot = store.snapshot();
            self.in_background(rules, |engine| {
                engine.row_filter_for(&snapshot, rules).map(drop)
            });
            let mut cache = self.spatial.row_filters.lock_unpoisoned();
            let gave_up = cache.gave_up(&key);
            match cache.reading.get_mut(&key) {
                Some(again)
                    if !gave_up && *again && snapshot.generation() < Some(store.generation()) =>
                {
                    *again = false;
                }
                _ => {
                    cache.reading.remove(&key);
                    return;
                }
            }
        }
    }

    /// Computes the queued rules one after the other, each over the store as it is when its
    /// turn comes.
    fn compute_queued(&self) {
        let Dataset::TripleTrail(store) = self.store() else {
            return;
        };
        loop {
            let rules = {
                let mut cache = self.spatial.row_filters.lock_unpoisoned();
                let Some(rules) = cache.queue.pop_front() else {
                    cache.worker = false;
                    return;
                };
                rules
            };
            let snapshot = store.snapshot();
            self.in_background(&rules, |engine| {
                let filter = engine.row_filter_for(&snapshot, &rules)?;
                // What the first reads through the filter would work out (#889), here too.
                snapshot.clone().with_rows(Some(filter)).prepare_rows();
                Ok(())
            });
            let mut cache = self.spatial.row_filters.lock_unpoisoned();
            let key = self.row_key(&rules);
            let again = !cache.gave_up(&key)
                && cache.queued.get(&key) == Some(&true)
                && snapshot.generation() < Some(store.generation());
            if again {
                cache.queued.insert(key, false);
                cache.queue.push_back(rules);
            } else {
                cache.queued.remove(&key);
            }
        }
    }

    /// The filter of `rules` over the quads of `snapshot`: the one compiled before for the same
    /// generation of the store, or compiled now (and kept), once for every request that needs
    /// it at the same time. The filter and the query that uses it must read the same snapshot,
    /// or a write between them would be shown unjudged.
    pub fn row_filter_for(
        &self,
        snapshot: &Snapshot,
        rules: &RowRules,
    ) -> Result<Arc<RowFilter>, Error> {
        let Some(generation) = snapshot.generation() else {
            let mut filter = compiler()?.compile(snapshot, rules, &|| self.is_cancelled())?;
            hide_triple_terms(snapshot, rules, &mut filter);
            hide_inferred(snapshot, rules, self.rdfs_entailment(), &mut filter);
            return Ok(Arc::new(filter));
        };
        let key = self.row_key(rules);
        loop {
            let (base, flight) = {
                let mut cache = self.spatial.row_filters.lock_unpoisoned();
                if cache.generation == generation
                    && let Some(filter) = cache.filters.get(&key)
                {
                    return Ok(Arc::clone(filter));
                }
                if let Some(flight) = cache.flights.get(&(generation, key.clone())).cloned() {
                    drop(cache);
                    // Another request computes it: its filter, or a compute of our own if it
                    // failed (it may have been cancelled).
                    match self.wait_for(&flight)? {
                        Some(filter) => return Ok(filter),
                        None => continue,
                    }
                }
                let flight = Arc::new(Flight::default());
                cache
                    .flights
                    .insert((generation, key.clone()), Arc::clone(&flight));
                (earlier_filter(&cache, &key, generation), flight)
            };
            return self.lead(snapshot, rules, generation, key, base, flight);
        }
    }

    /// Computes the filter of a [`Flight`] this request registered, keeps it, and hands it to
    /// the requests waiting for it.
    fn lead(
        &self,
        snapshot: &Snapshot,
        rules: &RowRules,
        generation: u64,
        key: CacheKey,
        base: Option<(u64, Arc<RowFilter>)>,
        flight: Arc<Flight>,
    ) -> Result<Arc<RowFilter>, Error> {
        {
            let mut landing = Landing {
                cache: &self.spatial.row_filters,
                key: Some((generation, key.clone())),
                flight,
                filter: None,
            };
            let filter =
                Arc::new(self.compute_filter(snapshot, rules, generation, base, key.1.clone())?);
            let mut cache = self.spatial.row_filters.lock_unpoisoned();
            // Only a newer generation replaces what is kept: a query on an older snapshot does
            // not throw away the filters of the current one.
            if generation > cache.generation || cache.filters.is_empty() {
                if !cache.filters.is_empty() {
                    let filters = std::mem::take(&mut cache.filters);
                    cache.previous = Some((cache.generation, filters));
                }
                cache.generation = generation;
            }
            if cache.generation == generation {
                if cache.filters.len() >= CACHED {
                    cache.filters.clear();
                }
                cache.filters.insert(key.clone(), Arc::clone(&filter));
            }
            let newer = cache
                .ready
                .get(&key)
                .is_none_or(|r| r.view.generation() < Some(generation));
            if newer {
                if cache.ready.len() >= CACHED && !cache.ready.contains_key(&key) {
                    cache.ready.retain(|_, r| r.read.elapsed() < READY_IDLE);
                    if let Some(oldest) = cache
                        .ready
                        .iter()
                        .min_by_key(|(_, r)| r.read)
                        .map(|(k, _)| k.clone())
                        .filter(|_| cache.ready.len() >= CACHED)
                    {
                        cache.ready.remove(&oldest);
                    }
                }
                let read = cache.ready.get(&key).map_or_else(Instant::now, |r| r.read);
                cache.ready.insert(
                    key.clone(),
                    Ready {
                        view: snapshot.again(),
                        filter: Arc::clone(&filter),
                        rules: rules.clone(),
                        read,
                    },
                );
            }
            drop(cache);
            landing.filter = Some(Arc::clone(&filter));
            Ok(filter)
        }
    }

    /// Waits for another request's compute; `None` when it failed.
    fn wait_for(&self, flight: &Flight) -> Result<Option<Arc<RowFilter>>, Error> {
        let mut done = flight.done.lock_unpoisoned();
        loop {
            if let Some(filter) = &*done {
                return Ok(filter.clone());
            }
            self.check_cancelled()?;
            done = flight
                .finished
                .wait_timeout(done, Duration::from_millis(50))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    /// Compiles the filter of `rules` over `snapshot`, from `base` (the filter of an earlier
    /// generation) where the writes since allow.
    fn compute_filter(
        &self,
        snapshot: &Snapshot,
        rules: &RowRules,
        generation: u64,
        base: Option<(u64, Arc<RowFilter>)>,
        entailed: Option<NamedNode>,
    ) -> Result<RowFilter, Error> {
        let cancelled = || self.is_cancelled();
        let incremental = match (&base, self.store()) {
            (Some((from, before)), Dataset::TripleTrail(store)) => {
                match store.touched_between(*from, generation) {
                    Some((mut resources, predicates)) => {
                        // The triple terms are judged again too: what hides them may have
                        // changed with any write (hide_triple_terms adds them back).
                        let terms = snapshot.triple_terms();
                        if !terms.is_empty() {
                            resources.extend(terms.iter().map(|t| t.id));
                            resources.sort_unstable();
                            resources.dedup();
                        }
                        compiler()?.compile_incremental(
                            snapshot,
                            rules,
                            before,
                            &resources,
                            &predicates,
                            &cancelled,
                        )?
                    }
                    None => None,
                }
            }
            _ => None,
        };
        let mut filter = match incremental {
            Some(filter) => filter,
            None => compiler()?.compile(snapshot, rules, &cancelled)?,
        };
        hide_triple_terms(snapshot, rules, &mut filter);
        hide_inferred(snapshot, rules, entailed, &mut filter);
        Ok(filter)
    }
}

/// The filter of `key` of the newest generation before `generation` that the cache holds, to
/// bring up to date.
fn earlier_filter(cache: &Cache, key: &CacheKey, generation: u64) -> Option<(u64, Arc<RowFilter>)> {
    let earlier = |g: u64, filters: &HashMap<CacheKey, Arc<RowFilter>>| {
        (g < generation)
            .then(|| filters.get(key).map(|f| (g, Arc::clone(f))))
            .flatten()
    };
    earlier(cache.generation, &cache.filters)
        .or_else(|| {
            cache
                .previous
                .as_ref()
                .and_then(|(g, filters)| earlier(*g, filters))
        })
        .or_else(|| {
            let ready = cache.ready.get(key)?;
            let g = ready.view.generation()?;
            (g < generation).then(|| (g, Arc::clone(&ready.filter)))
        })
}

/// The graph an entailment is written to when no other is named.
pub const INFERRED_GRAPH: &str = "urn:tripletrail:inferred";

/// Hides the graph of the kept entailment (`entailed`) and [`INFERRED_GRAPH`], which holds the
/// one kept before when it is no longer, from a caller some rows or properties are hidden from:
/// what is entailed follows from every row, and doesn't say from which. The rules are judged
/// with it before.
fn hide_inferred(
    snapshot: &Snapshot,
    rules: &RowRules,
    entailed: Option<NamedNode>,
    filter: &mut RowFilter,
) {
    let hides = |r: &RowRule| !matches!(r, RowRule::EditableIf { .. });
    if !rules.rules.iter().any(hides) {
        return;
    }
    let usual = NamedNode::new_unchecked(INFERRED_GRAPH);
    for graph in entailed.iter().chain([&usual]) {
        if let Some(id) = snapshot.term_id(graph.as_ref().into()) {
            filter.hide_graph(id);
        }
    }
}

/// Hides the RDF 1.2 triple terms whose triple `filter` hides (enterprise #9): a reader of
/// `<<( s p o )>>`, of `rdf:reifies` or of an annotation would otherwise see a triple the rules
/// hide. Under rules that hide anything, nested triple terms are hidden whole, as sparql-guard
/// does.
fn hide_triple_terms(snapshot: &Snapshot, rules: &RowRules, filter: &mut RowFilter) {
    if rules.rules.is_empty() {
        return;
    }
    let terms = snapshot.triple_terms();
    if !terms.is_empty() {
        filter.hide_triple_terms(&terms, true);
    }
}

fn need_tripletrail() -> Error {
    Error::Request("Row-level access rules need the tripletrail store".to_owned())
}
