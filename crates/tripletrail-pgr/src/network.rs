use crate::affected::{self, Plan};
use crate::constraint::Constraint;
use crate::held::HeldRows;
use crate::service::PgrError;
use oxigraph::model::{Term, Variable};
use oxigraph::sparql::{QueryDataset, QueryResults, SparqlEvaluator};
use spargebra::algebra::{
    AggregateExpression, Expression, GraphPattern, OrderExpression, PropertyPathExpression,
};
use spargebra::term::NamedNodePattern;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tripletrail_geo::sync::LockUnpoisoned;
use tripletrail_routing::{Cch, FxMap, FxSet, Graph, GraphBuilder, InternedGraph};
use tripletrail_store::{Dataset, HeldTables, IdRows, RowView, Snapshot, SubSelects, TermId};

/// The state of a built network, as `tt:networkInfo` reports it.
#[derive(Debug, Clone)]
pub struct NetworkInfo {
    pub vertices: usize,
    /// Distinct edge ids.
    pub edges: usize,
    /// Edge-set rows.
    pub rows: usize,
    pub arcs: usize,
    pub has_cost: bool,
    /// The `?c_*` columns, without `?`.
    pub columns: Vec<String>,
    /// Whether the contraction hierarchy has been built (or loaded).
    pub hierarchy: bool,
    /// Filtered graphs (`tt:constraint`, `tt:shapes`, `tt:vehicle`) cached on the network.
    pub filters: usize,
    /// How many of those have the hierarchy customized for them.
    pub customized: usize,
    pub stats: BuildStats,
    pub hierarchy_time: Option<Duration>,
    /// Whether the network is saved in the cache directory.
    pub persisted: bool,
}

/// Timings and sizes of one network build.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildStats {
    /// Evaluating the edge sub-select.
    pub edge_query: Duration,
    /// Interning terms and building the CSR graph.
    pub build: Duration,
    pub rows: usize,
    pub vertices: usize,
    pub arcs: usize,
    /// Customizing the hierarchy of the network this one replaced, when the write that made
    /// it stale left the vertices as they were (only costs or arcs between them changed).
    pub customize: Option<Duration>,
    /// When only the edges that a write touched were evaluated again: how many (see
    /// [`Network::renew`]).
    pub renewed: Option<usize>,
}

/// A routing graph built from an edge set, keyed by RDF terms.
#[derive(Debug)]
pub struct Network {
    pub graph: InternedGraph<Term>,
    pub stats: BuildStats,
    /// Whether the edge set has a `?cost` column (without one every arc costs 1).
    pub has_cost: bool,
    /// `(capacity, reverse_capacity)` of every row of `graph.rows` (negative for no arc),
    /// when the edge set has a `?capacity` column (the flow functions).
    pub capacities: Option<Vec<(f64, f64)>>,
    /// The extra `?c_*` columns of the edge set, when it projects any.
    pub extras: Option<Extras>,
    /// The `?geom` of every row of `graph.rows`, when the edge set projects `?geom`.
    pub geoms: Option<Vec<Option<Arc<Term>>>>,
    /// The first row of every edge id, built on first use.
    edge_rows: OnceLock<Vec<u32>>,
    /// Vertex coordinates from `?x1 ?y1 ?x2 ?y2`, or else from the ends of the geometries.
    vertex_xy: OnceLock<Vec<Option<(f64, f64)>>>,
    /// Graphs without the edges a filter (`tt:constraint`, `tt:shapes`, `tt:vehicle`)
    /// rejects, by filter key, with what they read in the store; the last used last.
    constrained: Mutex<Vec<(String, FilterReads, Arc<Constrained>)>>,
    /// What single compatibility rules say of every edge, by rule and the vehicle's values,
    /// with what they read in the store; the last used last (#944).
    rule_results: Mutex<Vec<(String, FilterReads, Arc<RuleResults>)>>,
    /// What is worked out from the terms alone.
    names: Arc<Names>,
    /// What the network was built from, to bring it up to date after a write (see
    /// [`Network::renew`]); `None` when that can't be done.
    source: Option<Source>,
    hierarchy: OnceLock<Cch>,
    /// The hierarchy as read from the network's file, not yet checked and customized: that
    /// takes seconds on a large network, so it is done on first use, by the queries that need
    /// the hierarchy (see [`Network::hierarchy`]).
    saved_hierarchy: Mutex<Option<tripletrail_routing::SavedHierarchy>>,
    /// How long building the hierarchy took (unknown when it was loaded or adopted).
    hierarchy_time: OnceLock<Duration>,
    /// Where the network is saved, when the cache keeps networks on disk.
    file: Option<Persisted>,
    /// The cache generation the network is current for.
    generation: AtomicU64,
}

/// What a network's vertex and edge terms give, shared with the networks made from it that
/// have the same terms. Each is built on first use.
#[derive(Debug, Default)]
struct Names {
    /// The edge ids by their key (see [`Network::edge_id`]).
    edge_ids: OnceLock<HashMap<String, u32>>,
    /// Vertex and edge ids in pgRouting's id order (see [`Network::id_order`]).
    id_order: OnceLock<(Vec<u32>, Vec<u32>)>,
    /// Every vertex's position when the vertices are sorted by their text.
    text_ranks: OnceLock<Vec<u32>>,
}

/// The query and the data a network was built from.
#[derive(Debug)]
struct Source {
    pattern: GraphPattern,
    /// The parts of the pattern (see [`union_branches`]), each with the way from its data to
    /// its edges.
    branches: Vec<(GraphPattern, Plan)>,
    /// The store's generation whose quads the rows are of.
    generation: AtomicU64,
}

impl Source {
    /// `None` for an edge query whose edges can't be followed from its data.
    fn new(pattern: &GraphPattern, prefix: &str, generation: u64) -> Option<Self> {
        let id = Variable::new_unchecked(format!("{prefix}id"));
        let branches = union_branches(pattern)
            .into_iter()
            .map(|b| Plan::new(&b, &id).map(|plan| (b, plan)))
            .collect::<Option<_>>()?;
        Some(Self {
            pattern: pattern.clone(),
            branches,
            generation: AtomicU64::new(generation),
        })
    }
}

/// What [`Network::renew`] made of a network after a write.
#[derive(Debug)]
pub enum Renewed {
    /// The write changed none of its edges: it is as good as new.
    Same,
    /// The network with the rows of the edges the write touched replaced.
    Changed(Box<Network>),
}

/// The file a network is saved to, and what it must match to be reused.
#[derive(Debug, Clone)]
struct Persisted {
    path: PathBuf,
    key: String,
    directed: bool,
    /// The cache's [`NetworkCache::files`] flag, set before the file is written.
    files: Arc<AtomicBool>,
}

/// The extra `?c_*` columns of an edge set: their names (without `?`) and, row by row, their
/// values (`values[row * names.len() + column]`).
#[derive(Debug, Clone)]
pub struct Extras {
    pub names: Vec<String>,
    pub values: Vec<Option<Term>>,
}

impl Extras {
    pub fn row(&self, row: usize) -> &[Option<Term>] {
        let n = self.names.len();
        &self.values[row * n..(row + 1) * n]
    }
}

/// A network's graph without the edges a constraint rejects, and the network's contraction
/// hierarchy customized for it (on first use).
#[derive(Debug)]
pub struct Constrained {
    pub graph: Graph,
    /// Rejected edges, by edge id.
    pub disabled: Vec<bool>,
    /// What the rules say of the edges that are left, when the request needs to know.
    pub grades: Option<Grades>,
    /// How many rules were checked one by one to make it.
    pub rules_checked: usize,
    /// What to tell the user when no edge has a value for any of the rules (#2029).
    pub unused_rules: Option<String>,
    hierarchy: OnceLock<Cch>,
    /// Evaluating the constraint and filtering the graph.
    pub build: Duration,
}

impl Constrained {
    /// What the rules add to the costs, by edge id, when the request gives any penalty.
    pub fn penalties(&self) -> Option<&[f64]> {
        self.grades.as_ref()?.penalties.as_deref()
    }

    /// Whether the hierarchy has been customized for this graph yet.
    pub fn is_customized(&self) -> bool {
        self.hierarchy.get().is_some()
    }

    /// Roughly how many bytes it takes.
    fn approx_bytes(&self) -> usize {
        self.graph.approx_bytes()
            + self.disabled.len()
            + self.grades.as_ref().map_or(0, |g| {
                g.results.len() + g.penalties.as_ref().map_or(0, |p| p.len() * 8)
            })
            + self.hierarchy.get().map_or(0, Cch::approx_bytes)
    }
}

/// What a filtered graph depends on besides the network's edge rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterReads {
    /// Only the rows (`tt:constraint`).
    Rows,
    /// Quads with these predicates, in any graph (SHACL shapes and compatibility rules read
    /// the shapes or rules graph and follow paths in the data).
    Predicates(BTreeSet<String>),
    /// Any quad (a closed shape reads every property of its focus nodes).
    Any,
}

impl FilterReads {
    /// Whether a write of quads with `predicates` can change the filter. Writes of SHACL or
    /// compatibility terms always can: they may change the shapes.
    fn affected_by(&self, predicates: &HashSet<&str>) -> bool {
        match self {
            Self::Rows => false,
            Self::Any => true,
            Self::Predicates(reads) => predicates.iter().any(|p| {
                reads.contains(*p)
                    || p.starts_with("http://www.w3.org/ns/shacl#")
                    || p.starts_with(tripletrail_shacl::compat::NS)
            }),
        }
    }
}

/// How many constrained graphs a network keeps.
const CONSTRAINED_CACHE: usize = 8;

/// Of how many single rules a network keeps the results: two bits per edge each.
const RULE_CACHE: usize = 256;

/// What a rule, or all that are checked, say of an edge; the worst is the greatest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuleResult {
    #[default]
    Pass,
    Unknown,
    Fail,
}

impl RuleResult {
    /// As `tt:result` gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Unknown => "unknown",
            Self::Fail => "fail",
        }
    }
}

/// What the chosen rules say of every edge, by edge id.
#[derive(Debug)]
pub struct Grades {
    /// The worst result.
    pub results: Vec<RuleResult>,
    /// The sum of the penalties, as a multiple of the edge's cost, when the request gives any.
    pub penalties: Option<Vec<f64>>,
}

/// What a filter does to a network.
#[derive(Debug)]
pub struct Filter {
    /// The edges it rejects, by edge id.
    pub disabled: Vec<bool>,
    pub reads: FilterReads,
    pub grades: Option<Grades>,
    /// How many rules were checked one by one for it.
    pub rules_checked: usize,
    /// See [`Constrained::unused_rules`].
    pub unused_rules: Option<String>,
}

/// One rule's result for every edge.
#[derive(Debug)]
pub(crate) struct RuleResults {
    failed: Vec<u64>,
    unknown: Vec<u64>,
}

impl RuleResults {
    pub(crate) fn new(edges: usize) -> Self {
        let words = edges.div_ceil(64);
        Self {
            failed: vec![0; words],
            unknown: vec![0; words],
        }
    }

    /// Adds the result of one of the edge's focus nodes: the worst of them counts.
    pub(crate) fn add(&mut self, edge: u32, result: RuleResult) {
        let (word, bit) = (edge as usize / 64, 1u64 << (edge % 64));
        match result {
            RuleResult::Pass => {}
            RuleResult::Unknown => self.unknown[word] |= bit,
            RuleResult::Fail => self.failed[word] |= bit,
        }
    }

    pub(crate) fn of(&self, edge: usize) -> RuleResult {
        let (word, bit) = (edge / 64, 1u64 << (edge % 64));
        if self.failed[word] & bit != 0 {
            RuleResult::Fail
        } else if self.unknown[word] & bit != 0 {
            RuleResult::Unknown
        } else {
            RuleResult::Pass
        }
    }

    fn approx_bytes(&self) -> usize {
        (self.failed.len() + self.unknown.len()) * 8
    }
}

/// One usable row of an edge set.
struct EdgeRow {
    id: Term,
    source: Term,
    target: Term,
    cost: f64,
    reverse_cost: Option<f64>,
    source_xy: Option<(f64, f64)>,
    target_xy: Option<(f64, f64)>,
    /// `(capacity, reverse_capacity)`, when the edge set has a `?capacity` column.
    capacity: Option<(f64, f64)>,
    /// Values of the extra `?c_*` columns.
    extra: Vec<Option<Term>>,
    geom: Option<Term>,
}

/// The bytes of an [`EdgeRow`] besides its terms.
const EDGE_BYTES: usize = size_of::<EdgeRow>() - 4 * size_of::<Option<Term>>();

/// Which optional columns an edge set projects.
#[derive(Clone, Default)]
struct Columns {
    cost: bool,
    capacity: bool,
    geom: bool,
    /// Whether it has `?x1 ?y1 ?x2 ?y2`.
    coords: bool,
    /// Names of the extra `?c_*` columns.
    extras: Vec<String>,
}

impl Network {
    /// Evaluates an edge sub-select on the store and builds the graph. `evaluator` makes the
    /// evaluator: the branches of a top-level `UNION` are evaluated in parallel, one evaluator
    /// each.
    pub fn build(
        store: &Dataset,
        evaluator: &(dyn Fn() -> SparqlEvaluator + Sync),
        pattern: &GraphPattern,
        directed: bool,
    ) -> Result<Self, PgrError> {
        let held = HeldRows::new(None);
        let plain = SubSelects::default();
        Self::build_prefixed(
            store, None, None, evaluator, &plain, pattern, directed, "", &held,
        )
    }

    /// Like [`Network::build`], reading the columns whose names start with `prefix`
    /// (`?fine_id ?fine_source ...` for the fine network of hierarchical routing).
    /// `dataset`: the graphs the edge sub-select reads (a caller limited to some graphs,
    /// #203); `None` reads the store's own. `rows`: what a caller under row rules sees
    /// (#202); `None` reads every row. `sub_selects` plans the edge sub-select. `held` counts
    /// the edges' memory.
    #[allow(clippy::too_many_arguments)]
    pub fn build_prefixed(
        store: &Dataset,
        dataset: Option<&QueryDataset>,
        rows: Option<&RowView>,
        evaluator: &(dyn Fn() -> SparqlEvaluator + Sync),
        sub_selects: &SubSelects,
        pattern: &GraphPattern,
        directed: bool,
        prefix: &str,
        held: &HeldRows,
    ) -> Result<Self, PgrError> {
        let start = Instant::now();
        // One view for all branches, whose generation says which data the network is of.
        let view = match (store, rows) {
            (Dataset::TripleTrail(s), None) => Some(s.snapshot()),
            _ => None,
        };
        let read = Read {
            store,
            view: view.as_ref(),
            dataset,
            rows,
            sub_selects,
            prefix,
            held,
        };
        let parts = union_branches(pattern);
        let rows: Vec<(Vec<EdgeRow>, Columns)> = if parts.len() == 1 {
            vec![edge_rows(read, evaluator(), &parts[0])?]
        } else {
            // The calling query's tables, which the spatial rewrite puts in a branch.
            let tables = &HeldTables::of_thread();
            std::thread::scope(|scope| {
                let workers: Vec<_> = parts
                    .iter()
                    .map(|part| {
                        scope.spawn(move || tables.scope(|| edge_rows(read, evaluator(), part)))
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|w| {
                        w.join().unwrap_or_else(|_| {
                            Err(PgrError::EdgeQuery("an edge query thread panicked".into()))
                        })
                    })
                    .collect::<Result<_, _>>()
            })?
        };
        let edge_query = start.elapsed();
        let t = Instant::now();
        let columns = rows.first().map(|r| r.1.clone()).unwrap_or_default();
        let mut capacities = columns.capacity.then(Vec::new);
        let mut geoms = columns.geom.then(Vec::new);
        let mut extras = (!columns.extras.is_empty()).then(|| Extras {
            names: columns.extras.clone(),
            values: Vec::new(),
        });
        let mut builder = GraphBuilder::<Term>::default();
        for r in rows.into_iter().flat_map(|r| r.0) {
            if let (Some(list), Some(c)) = (&mut capacities, r.capacity) {
                list.push(c);
            }
            if let Some(list) = &mut geoms {
                list.push(r.geom.map(Arc::new));
            }
            if let Some(x) = &mut extras {
                x.values.extend(r.extra);
            }
            builder.add(
                r.id,
                &r.source,
                &r.target,
                r.cost,
                r.reverse_cost,
                r.source_xy,
                r.target_xy,
            );
        }
        let rows = builder.len();
        let graph = builder.build(directed);
        let stats = BuildStats {
            edge_query,
            build: t.elapsed(),
            rows,
            vertices: graph.graph.num_vertices(),
            arcs: graph.graph.num_arcs(),
            customize: None,
            renewed: None,
        };
        Ok(Self {
            graph,
            stats,
            has_cost: columns.cost,
            capacities,
            extras,
            geoms,
            edge_rows: OnceLock::new(),
            vertex_xy: OnceLock::new(),
            constrained: Mutex::default(),
            rule_results: Mutex::default(),
            names: Arc::default(),
            source: view
                .and_then(|v| v.generation())
                .and_then(|generation| Source::new(pattern, prefix, generation)),
            hierarchy: OnceLock::new(),
            saved_hierarchy: Mutex::default(),
            hierarchy_time: OnceLock::new(),
            file: None,
            generation: AtomicU64::new(0),
        })
    }
}

/// Up to how many changed quads are followed to their edges; more are a build's work.
const RENEW_QUADS: usize = 10_000;

/// Up to which part of a network's edges is evaluated again rather than building it anew, and
/// how many edges are always few enough.
const RENEW_PART: usize = 10;
const RENEW_FEW: usize = 100;

impl Network {
    /// This network brought up to date with the writes since it was built, by evaluating the
    /// edge query for the edges they touched only (#1732). `None` when a build is needed: the
    /// changes are not known (a load, a compaction, many writes ago), their edges can't be
    /// told or are a large part of the network, or the evaluation failed. The parameters are
    /// those of [`Network::build_prefixed`], for a caller without row rules.
    pub fn renew(
        &self,
        store: &Dataset,
        dataset: Option<&QueryDataset>,
        evaluator: &(dyn Fn() -> SparqlEvaluator + Sync),
        pattern: &GraphPattern,
        directed: bool,
        prefix: &str,
    ) -> Option<Renewed> {
        let start = Instant::now();
        let source = self.source.as_ref().filter(|s| s.pattern == *pattern)?;
        let Dataset::TripleTrail(of) = store else {
            return None;
        };
        let view = of.snapshot();
        let now = view.generation()?;
        let since = source.generation.load(Ordering::SeqCst);
        let mut changed = of.changed_between(since, now)?;
        let predicates: HashSet<u64> = source
            .branches
            .iter()
            .flat_map(|(_, plan)| plan.predicates())
            .filter_map(|p| view.term_id(p.into()))
            .map(|id| id.0)
            .collect();
        changed.retain(|c| predicates.contains(&c[1]));
        if changed.len() > RENEW_QUADS {
            return None;
        }
        let limit = RENEW_FEW.max(self.graph.edges.len() / RENEW_PART);
        let mut ids = FxSet::default();
        let mut columns = None;
        let mut rows = Vec::new();
        let held = HeldRows::new(None);
        // A few edges by id: the evaluator reads them as they are written.
        let sub_selects = &SubSelects::default();
        tripletrail_store::table_scope(|| {
            let read = Read {
                store,
                view: Some(&view),
                dataset,
                rows: None,
                sub_selects,
                prefix,
                held: &held,
            };
            for (_, plan) in &source.branches {
                plan.edges(store, &view, dataset, evaluator, &changed, limit, &mut ids)?;
            }
            // An id that the store doesn't know (any more) has no rows.
            let known: Vec<TermId> = ids
                .iter()
                .filter_map(|id| view.term_id(id.as_ref()))
                .collect();
            if known.is_empty() {
                return Some(());
            }
            let table = |v: &Variable| {
                let ids = IdRows {
                    width: 1,
                    ids: known.clone(),
                };
                affected::table_pattern([v], ids)
            };
            let id = Variable::new_unchecked(format!("{prefix}id"));
            for (branch, _) in &source.branches {
                let part = affected::limited(branch, &id, &table)?;
                // An error is the build's to report, if it is one there.
                let (part, c) = edge_rows(read, evaluator(), &part).ok()?;
                rows.extend(part);
                columns.get_or_insert(c);
            }
            Some(())
        })?;
        if ids.is_empty() {
            source.generation.fetch_max(now, Ordering::SeqCst);
            return Some(Renewed::Same);
        }
        let edge_query = start.elapsed();
        let t = Instant::now();
        let mut network = self.replaced(&ids, rows, columns.as_ref(), directed)?;
        network.stats = BuildStats {
            edge_query,
            build: t.elapsed(),
            rows: network.graph.rows.len(),
            vertices: network.graph.graph.num_vertices(),
            arcs: network.graph.graph.num_arcs(),
            customize: None,
            renewed: Some(ids.len()),
        };
        network.source = Source::new(pattern, prefix, now);
        Some(Renewed::Changed(Box::new(network)))
    }

    /// A network with this one's rows, but `rows` for the edges `ids`. `None` when the
    /// coordinates of its vertices can't be told from this one's.
    fn replaced(
        &self,
        ids: &FxSet<Term>,
        rows: Vec<EdgeRow>,
        columns: Option<&Columns>,
        directed: bool,
    ) -> Option<Self> {
        let old = &self.graph;
        let coords = old.graph.coords();
        if columns.is_some_and(|c| c.coords)
            && (coords.is_none()
                || rows
                    .iter()
                    .any(|r| r.source_xy.is_none() || r.target_xy.is_none()))
        {
            return None;
        }
        // The rows of each edge, in its place among the others or, for a new one, at the end.
        let mut index: FxMap<&Term, usize> = FxMap::default();
        let mut parts: Vec<Vec<EdgeRow>> = Vec::new();
        for id in ids {
            index.insert(id, parts.len());
            parts.push(Vec::new());
        }
        for r in rows {
            let part = *index.get(&r.id)?;
            parts[part].push(r);
        }
        let part_of: Vec<Option<usize>> = old.edges.iter().map(|e| index.get(e).copied()).collect();
        let mut order: Vec<Place> = Vec::with_capacity(old.rows.len() + ids.len());
        let mut placed = vec![false; parts.len()];
        let mut place = |part: usize, order: &mut Vec<Place>| {
            if !std::mem::replace(&mut placed[part], true) {
                order.extend((0..parts[part].len()).map(|i| Place::New(part, i)));
            }
        };
        for (i, r) in old.rows.iter().enumerate() {
            match part_of[r.id as usize] {
                Some(part) => place(part, &mut order),
                None => order.push(Place::Old(i)),
            }
        }
        for part in 0..parts.len() {
            place(part, &mut order);
        }
        let capacities = self.capacities.as_ref().map(|list| {
            let new = |p: usize, i: usize| parts[p][i].capacity.unwrap_or((-1.0, -1.0));
            order.iter().map(|at| at.get(|i| list[i], new)).collect()
        });
        let geoms = self.geoms.as_ref().map(|list| {
            let new = |p: usize, i: usize| parts[p][i].geom.clone().map(Arc::new);
            order
                .iter()
                .map(|at| at.get(|i| list[i].clone(), new))
                .collect()
        });
        let extras = self.extras.as_ref().map(|x| Extras {
            names: x.names.clone(),
            values: order
                .iter()
                .flat_map(|at| at.get(|i| x.row(i).to_vec(), |p, i| parts[p][i].extra.clone()))
                .collect(),
        });
        let (graph, names) = match self.same_terms(&order, &parts, directed) {
            Some(graph) => (graph, Arc::clone(&self.names)),
            None => {
                let mut builder = GraphBuilder::<Term>::with_capacity(old.edges.len());
                let xy = |v: u32| coords.map(|c| c[v as usize]);
                for at in &order {
                    match *at {
                        Place::Old(i) => {
                            let r = old.rows[i];
                            builder.add(
                                old.edges[r.id as usize].clone(),
                                &old.vertices[r.source as usize],
                                &old.vertices[r.target as usize],
                                r.cost,
                                r.reverse_cost,
                                xy(r.source),
                                xy(r.target),
                            );
                        }
                        Place::New(p, i) => {
                            let r = &parts[p][i];
                            builder.add(
                                r.id.clone(),
                                &r.source,
                                &r.target,
                                r.cost,
                                r.reverse_cost,
                                r.source_xy,
                                r.target_xy,
                            );
                        }
                    }
                }
                (builder.build(directed), Arc::default())
            }
        };
        Some(Self {
            graph,
            stats: self.stats,
            has_cost: self.has_cost,
            capacities,
            extras,
            geoms,
            edge_rows: OnceLock::new(),
            vertex_xy: OnceLock::new(),
            constrained: Mutex::default(),
            rule_results: Mutex::default(),
            names,
            source: None,
            hierarchy: OnceLock::new(),
            saved_hierarchy: Mutex::default(),
            hierarchy_time: OnceLock::new(),
            file: None,
            generation: AtomicU64::new(0),
        })
    }

    /// The graph of the rows `order` with this network's vertices and edges, when they are
    /// still the same: none new, none gone.
    fn same_terms(
        &self,
        order: &[Place],
        parts: &[Vec<EdgeRow>],
        directed: bool,
    ) -> Option<InternedGraph<Term>> {
        let old = &self.graph;
        let mut coords = old.graph.coords().map(<[_]>::to_vec);
        let mut edge_of: FxMap<&Term, u32> = parts
            .iter()
            .filter_map(|p| Some((&p.first()?.id, u32::MAX)))
            .collect();
        for (i, e) in old.edges.iter().enumerate() {
            if let Some(id) = edge_of.get_mut(e) {
                *id = i as u32;
            }
        }
        let mut edges = vec![false; old.edges.len()];
        let mut vertices = vec![false; old.vertices.len()];
        let mut rows = Vec::with_capacity(order.len());
        for at in order {
            let row = match *at {
                Place::Old(i) => old.rows[i],
                Place::New(p, i) => {
                    let r = &parts[p][i];
                    let id = *edge_of.get(&r.id).filter(|&&id| id != u32::MAX)?;
                    let (source, target) = (old.vertex_id(&r.source)?, old.vertex_id(&r.target)?);
                    if let Some(c) = &mut coords {
                        for (v, xy) in [(source, r.source_xy), (target, r.target_xy)] {
                            if let Some(xy) = xy {
                                c[v as usize] = xy;
                            }
                        }
                    }
                    tripletrail_routing::EdgeRow {
                        id,
                        source,
                        target,
                        cost: r.cost,
                        reverse_cost: r.reverse_cost,
                    }
                }
            };
            edges[row.id as usize] = true;
            vertices[row.source as usize] = true;
            vertices[row.target as usize] = true;
            rows.push(row);
        }
        if edges.contains(&false) || vertices.contains(&false) {
            return None;
        }
        let mut graph = Graph::build(old.vertices.len(), &rows, directed);
        if let Some(c) = coords {
            graph = graph.with_coords(c);
        }
        Some(InternedGraph {
            graph,
            vertex_ids: Arc::clone(&old.vertex_ids),
            vertices: Arc::clone(&old.vertices),
            edges: Arc::clone(&old.edges),
            rows,
        })
    }
}

/// Where a row of a renewed network comes from.
enum Place {
    /// This row of the network before.
    Old(usize),
    /// This part of the evaluated rows, and the row in it.
    New(usize, usize),
}

impl Place {
    fn get<T>(&self, old: impl Fn(usize) -> T, new: impl Fn(usize, usize) -> T) -> T {
        match *self {
            Self::Old(i) => old(i),
            Self::New(p, i) => new(p, i),
        }
    }
}

/// Splits `SELECT ... { A } UNION { B } ...` into one `SELECT` per branch, which together give
/// the same rows (a union is the concatenation of its branches). Anything else is one part.
fn union_branches(pattern: &GraphPattern) -> Vec<GraphPattern> {
    fn collect(p: &GraphPattern, out: &mut Vec<GraphPattern>) {
        match p {
            GraphPattern::Union { left, right } => {
                collect(left, out);
                collect(right, out);
            }
            other => out.push(other.clone()),
        }
    }
    let mut branches = Vec::new();
    match pattern {
        GraphPattern::Project { inner, variables } => {
            collect(inner, &mut branches);
            if branches.len() > 1 {
                return branches
                    .into_iter()
                    .map(|b| GraphPattern::Project {
                        inner: Box::new(b),
                        variables: variables.clone(),
                    })
                    .collect();
            }
        }
        GraphPattern::Union { .. } => {
            collect(pattern, &mut branches);
            return branches;
        }
        _ => {}
    }
    vec![pattern.clone()]
}

/// What an edge sub-select is evaluated on.
#[derive(Clone, Copy)]
struct Read<'a> {
    store: &'a Dataset,
    /// A view of the store to read; without one, the store as it is.
    view: Option<&'a Snapshot>,
    dataset: Option<&'a QueryDataset>,
    rows: Option<&'a RowView>,
    sub_selects: &'a SubSelects,
    /// What the names of the columns start with.
    prefix: &'a str,
    /// Counts the memory of the edges.
    held: &'a HeldRows,
}

/// Evaluates (part of) an edge sub-select and keeps the rows that make an edge.
fn edge_rows(
    read: Read<'_>,
    evaluator: SparqlEvaluator,
    pattern: &GraphPattern,
) -> Result<(Vec<EdgeRow>, Columns), PgrError> {
    let query = spargebra::Query::Select {
        dataset: None,
        pattern: pattern.clone(),
        base_iri: None,
    };
    let prefix = read.prefix;
    let QueryResults::Solutions(solutions) = read
        .sub_selects
        .evaluate(
            read.store,
            evaluator,
            query,
            read.dataset,
            read.rows,
            read.view,
        )
        .map_err(|e| PgrError::EdgeQuery(Box::new(e)))?
    else {
        return Err(PgrError::Request("the edge query must be a SELECT".into()));
    };
    let position = |name: &str| {
        solutions
            .variables()
            .iter()
            .position(|v| v.as_str().strip_prefix(prefix) == Some(name))
    };
    let required = |name: &str| {
        position(name).ok_or_else(|| {
            PgrError::Request(format!("the edge query must project ?{prefix}{name}"))
        })
    };
    let extra_columns: Vec<(usize, String)> = solutions
        .variables()
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            let name = v.as_str().strip_prefix(prefix)?;
            name.starts_with("c_").then(|| (i, name.to_owned()))
        })
        .collect();
    let geom = position("geom");
    let (id, source, target) = (required("id")?, required("source")?, required("target")?);
    // Without ?cost every arc costs 1, or its capacity for the flow functions (which only
    // read capacities); the request checks that functions needing costs get them.
    let cost = position("cost");
    let capacity = position("capacity");
    let reverse_capacity = position("reverse_capacity");
    let reverse_cost_column = position("reverse_cost");
    let reverse_cost = reverse_cost_column.or(reverse_capacity.filter(|_| cost.is_none()));
    let columns = Columns {
        cost: cost.is_some(),
        capacity: capacity.is_some(),
        geom: geom.is_some(),
        coords: ["x1", "y1", "x2", "y2"]
            .iter()
            .all(|c| position(c).is_some()),
        extras: extra_columns.iter().map(|c| c.1.clone()).collect(),
    };
    let coords = match (
        position("x1"),
        position("y1"),
        position("x2"),
        position("y2"),
    ) {
        (Some(a), Some(b), Some(c), Some(d)) => Some((a, b, c, d)),
        _ => None,
    };
    let mut rows = Vec::new();
    for solution in solutions {
        let solution = solution.map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
        let values = solution.values();
        // pgRouting ignores rows with NULL id/source/target/cost as well.
        let (Some(i), Some(s), Some(t)) = (&values[id], &values[source], &values[target]) else {
            continue;
        };
        let get = |p: usize| values[p].as_ref().and_then(number);
        // A bound cost that is not a number is refused, as pgRouting refuses a cost column
        // that is not numeric (#741): skipped, a cost from the wrong property dropped every
        // row, and the route came back empty with no hint. An unbound one skips the row (or
        // the reverse arc), as before.
        for (column, p) in [("cost", cost), ("reverse_cost", reverse_cost_column)] {
            if let Some(Some(value)) = p.map(|p| &values[p])
                && number(value).is_none()
            {
                return Err(PgrError::Request(format!(
                    "?{prefix}{column} of edge {i} is not a number ({value})"
                )));
            }
        }
        let capacity = match capacity {
            Some(p) => match get(p) {
                Some(c) => Some((c, reverse_capacity.and_then(get).unwrap_or(-1.0))),
                None => continue,
            },
            None => None,
        };
        let c = match (cost, capacity) {
            (Some(p), _) => match get(p) {
                Some(c) => c,
                None => continue,
            },
            (None, Some(c)) => c.0,
            (None, None) => 1.0,
        };
        let (source_xy, target_xy) = match coords {
            Some((a, b, c2, d)) => (get(a).zip(get(b)), get(c2).zip(get(d))),
            None => (None, None),
        };
        let row = EdgeRow {
            id: i.clone(),
            source: s.clone(),
            target: t.clone(),
            cost: c,
            reverse_cost: reverse_cost.and_then(get),
            source_xy,
            target_xy,
            capacity,
            extra: extra_columns
                .iter()
                .map(|&(i, _)| values[i].clone())
                .collect(),
            geom: geom.and_then(|p| values[p].clone()),
        };
        let terms = [&row.id, &row.source, &row.target].map(Some);
        let terms = terms.into_iter().chain([row.geom.as_ref()]);
        let extra = row.extra.iter().map(Option::as_ref);
        read.held
            .add(terms.chain(extra), EDGE_BYTES)
            .map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
        rows.push(row);
    }
    Ok((rows, columns))
}

impl Network {
    /// The customizable contraction hierarchy of the graph, built on first use.
    pub fn hierarchy(&self) -> &Cch {
        let mut built = false;
        let h = self.hierarchy.get_or_init(|| {
            let saved = self.saved_hierarchy.lock_unpoisoned().take();
            if let Some(h) = saved.and_then(|s| s.load(&self.graph.graph)) {
                return h;
            }
            built = true;
            let t = Instant::now();
            let h = Cch::build(&self.graph.graph);
            let _ = self.hierarchy_time.set(t.elapsed());
            h
        });
        if built {
            // Save again, now with the hierarchy.
            self.save();
        }
        h
    }

    /// Whether the network has a contraction hierarchy, built or still as saved.
    fn has_hierarchy(&self) -> bool {
        self.hierarchy.get().is_some() || self.saved_hierarchy.lock_unpoisoned().is_some()
    }

    /// What `tt:networkInfo` reports about the network.
    pub fn info(&self) -> NetworkInfo {
        let filters = self.constrained.lock_unpoisoned();
        NetworkInfo {
            vertices: self.graph.graph.num_vertices(),
            edges: self.graph.edges.len(),
            rows: self.graph.rows.len(),
            arcs: self.graph.graph.num_arcs(),
            has_cost: self.has_cost,
            columns: self
                .extras
                .as_ref()
                .map(|x| x.names.clone())
                .unwrap_or_default(),
            hierarchy: self.has_hierarchy(),
            filters: filters.len(),
            customized: filters.iter().filter(|f| f.2.is_customized()).count(),
            stats: self.stats,
            hierarchy_time: self.hierarchy_time.get().copied(),
            persisted: self.file.as_ref().is_some_and(|p| p.path.is_file()),
        }
    }

    /// Takes over the hierarchy of `old`, a network built from an earlier version of the data,
    /// when both have the same vertices: the hierarchy's topology still fits, and customizing
    /// it for the new costs is much cheaper than building a new one.
    fn adopt_hierarchy(&mut self, old: &Network) -> bool {
        if !old.has_hierarchy() {
            return false;
        }
        let h = old.hierarchy();
        let t = Instant::now();
        let (new, old) = (&self.graph, &old.graph);
        if new.vertices.len() != old.vertices.len() {
            return false;
        }
        let old_id: Option<Vec<u32>> = if new.vertices == old.vertices {
            Some((0..new.vertices.len() as u32).collect())
        } else {
            new.vertices.iter().map(|v| old.vertex_id(v)).collect()
        };
        let Some(mut h) = old_id.and_then(|ids| h.relabel(&ids)) else {
            return false;
        };
        if !h.customize(&new.graph) {
            return false;
        }
        let _ = self.hierarchy.set(h);
        self.stats.customize = Some(t.elapsed());
        true
    }

    /// Writes the network (and its hierarchy, once built) to its file, if it has one.
    /// Errors are ignored: the file is only a cache.
    fn save(&self) {
        // The file format has no capacities or geometries, and loaded networks are taken to
        // have costs.
        if self.capacities.is_some() || self.geoms.is_some() || !self.has_cost {
            return;
        }
        let Some(p) = &self.file else { return };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&self.generation.load(Ordering::SeqCst).to_le_bytes());
        put_str(&mut bytes, &p.key);
        for d in [self.stats.edge_query, self.stats.build] {
            bytes.extend_from_slice(&d.as_secs_f64().to_le_bytes());
        }
        // The extra `?c_*` columns (for `tt:constraint`), row by row.
        match &self.extras {
            None => bytes.push(0),
            Some(x) => {
                bytes.push(1);
                bytes.extend_from_slice(&(x.names.len() as u64).to_le_bytes());
                for n in &x.names {
                    put_str(&mut bytes, n);
                }
                bytes.extend_from_slice(&(x.values.len() as u64).to_le_bytes());
                for v in &x.values {
                    match v {
                        None => bytes.push(0),
                        Some(t) => {
                            bytes.push(1);
                            put_str(&mut bytes, &t.to_string());
                        }
                    }
                }
            }
        }
        self.graph.write(
            &mut bytes,
            p.directed,
            self.hierarchy.get(),
            Term::to_string,
        );
        p.files.store(true, Ordering::SeqCst);
        let tmp = p.path.with_extension("tmp");
        if std::fs::write(&tmp, &bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &p.path);
        }
    }

    /// Notes that the commit that made the store's generation `commit` changed nothing that the
    /// edge query reads.
    fn passed(&self, commit: u64) {
        if let Some(s) = &self.source {
            // Only when it holds what every commit before that one did.
            let _ = s.generation.compare_exchange(
                commit.wrapping_sub(1),
                commit,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
    }

    /// Marks the network current for a new cache generation, in its file too.
    fn set_generation(&self, generation: u64) {
        use std::io::Write;
        self.generation.store(generation, Ordering::SeqCst);
        if let Some(p) = &self.file
            && let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(&p.path)
        {
            // The generation is the first 8 bytes.
            let _ = f.write_all(&generation.to_le_bytes());
        }
    }

    /// Reads a saved network, if the file exists and matches the generation and key.
    fn load(p: Persisted, generation: u64) -> Option<Self> {
        let bytes = std::fs::read(&p.path).ok()?;
        let (saved, rest) = bytes.split_at_checked(8)?;
        if u64::from_le_bytes(saved.try_into().ok()?) != generation {
            return None;
        }
        let (key, rest) = take_str(rest)?;
        if key != p.key {
            return None;
        }
        let (times, rest) = rest.split_at_checked(16)?;
        let secs =
            |b: &[u8]| Duration::try_from_secs_f64(f64::from_le_bytes(b.try_into().ok()?)).ok();
        let (edge_query, build) = (secs(&times[..8])?, secs(&times[8..])?);
        let (&flag, mut rest) = rest.split_first()?;
        let extras = match flag {
            0 => None,
            1 => {
                let count = |rest: &mut &[u8]| -> Option<usize> {
                    let (n, r) = rest.split_at_checked(8)?;
                    *rest = r;
                    usize::try_from(u64::from_le_bytes(n.try_into().ok()?)).ok()
                };
                let n = count(&mut rest)?;
                let mut names = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    let (name, r) = take_str(rest)?;
                    names.push(name.to_owned());
                    rest = r;
                }
                let m = count(&mut rest)?;
                let mut values = Vec::with_capacity(m.min(rest.len()));
                for _ in 0..m {
                    let (&present, r) = rest.split_first()?;
                    rest = r;
                    values.push(if present == 1 {
                        let (t, r) = take_str(rest)?;
                        rest = r;
                        Some(saved_term(t)?)
                    } else {
                        None
                    });
                }
                Some(Extras { names, values })
            }
            _ => return None,
        };
        let (graph, directed, hierarchy) = InternedGraph::<Term>::read_lazy(rest, saved_term)?;
        if directed != p.directed {
            return None;
        }
        let stats = BuildStats {
            edge_query,
            build,
            rows: graph.rows.len(),
            vertices: graph.graph.num_vertices(),
            arcs: graph.graph.num_arcs(),
            customize: None,
            renewed: None,
        };
        Some(Self {
            graph,
            stats,
            has_cost: true,
            capacities: None,
            extras,
            geoms: None,
            edge_rows: OnceLock::new(),
            vertex_xy: OnceLock::new(),
            constrained: Mutex::default(),
            rule_results: Mutex::default(),
            names: Arc::default(),
            source: None,
            hierarchy: OnceLock::new(),
            saved_hierarchy: Mutex::new(hierarchy),
            hierarchy_time: OnceLock::new(),
            file: Some(p),
            generation: AtomicU64::new(generation),
        })
    }

    /// The vertex ids and the edge ids sorted in pgRouting's id order (numbers by value, then
    /// other terms by their text). Built on first use.
    pub(crate) fn id_order(&self) -> &(Vec<u32>, Vec<u32>) {
        self.names.id_order.get_or_init(|| {
            (
                crate::tables::ranks(&self.graph.vertices),
                crate::tables::ranks(&self.graph.edges),
            )
        })
    }

    /// Every vertex's position when the vertices are sorted by their N-Triples text. Built on
    /// first use.
    pub(crate) fn text_ranks(&self) -> &[u32] {
        self.names
            .text_ranks
            .get_or_init(|| text_ranks(&self.graph.vertices))
    }

    /// The first edge-set row of every edge id.
    pub fn edge_rows(&self) -> &[u32] {
        self.edge_rows.get_or_init(|| {
            let mut rows = vec![u32::MAX; self.graph.edges.len()];
            for (i, r) in self.graph.rows.iter().enumerate().rev() {
                rows[r.id as usize] = i as u32;
            }
            rows
        })
    }

    /// A group number for every edge id: the edges with the same value in the extra column
    /// `column` (of their first row) share one, and an edge without a value has its own.
    pub(crate) fn edge_groups(&self, column: &str) -> Result<Vec<u32>, PgrError> {
        let (extras, c) = self
            .extras
            .as_ref()
            .and_then(|x| Some((x, x.names.iter().position(|n| n == column)?)))
            .ok_or_else(|| PgrError::Request(format!("the edge set does not project ?{column}")))?;
        let mut numbers: HashMap<&Term, u32> = HashMap::new();
        let mut next = 0;
        let mut new = || {
            next += 1;
            next - 1
        };
        Ok(self
            .edge_rows()
            .iter()
            .map(|&row| match &extras.row(row as usize)[c] {
                Some(value) => *numbers.entry(value).or_insert_with(&mut new),
                None => new(),
            })
            .collect())
    }

    /// The geometry of edge `e` (of its first row), when the edge set has `?geom`.
    pub fn geom(&self, e: u32) -> Option<&Term> {
        let row = *self.edge_rows().get(e as usize)? as usize;
        self.geoms.as_ref()?.get(row)?.as_deref()
    }

    /// Vertex coordinates: from `?x1 ?y1 ?x2 ?y2` when every vertex has some, else from the
    /// first and last points of the edges' `?geom` (`None` where neither gives any).
    pub fn vertex_xy(&self) -> &[Option<(f64, f64)>] {
        self.vertex_xy.get_or_init(|| {
            if let Some(c) = self.graph.graph.coords() {
                return c.iter().copied().map(Some).collect();
            }
            let mut xy = vec![None; self.graph.vertices.len()];
            if let Some(geoms) = &self.geoms {
                for (r, g) in self.graph.rows.iter().zip(geoms) {
                    let Some((line, _)) = g.as_deref().and_then(crate::geometry::line) else {
                        continue;
                    };
                    let (a, b) = (line[0], line[line.len() - 1]);
                    xy[r.source as usize].get_or_insert((a.x, a.y));
                    xy[r.target as usize].get_or_insert((b.x, b.y));
                }
            }
            xy
        })
    }

    /// The graph without the edges `constraint` rejects (see [`crate::constraint`]), cached
    /// by the constraint's text, and whether it was built now. An edge is rejected when any
    /// of its rows fails.
    pub fn constrained(&self, constraint: &str) -> Result<(Arc<Constrained>, bool), PgrError> {
        self.filtered(constraint, |n| {
            Ok(Filter {
                disabled: n.constraint_rejects(constraint)?,
                reads: FilterReads::Rows,
                grades: None,
                rules_checked: 0,
                unused_rules: None,
            })
        })
    }

    /// Which edges (by edge id) `constraint` rejects: those with a row it does not accept.
    pub fn constraint_rejects(&self, constraint: &str) -> Result<Vec<bool>, PgrError> {
        let names = self
            .extras
            .as_ref()
            .map(|x| x.names.as_slice())
            .unwrap_or(&[]);
        let compiled = Constraint::parse(constraint, |n| names.iter().position(|x| x == n))?;
        let mut disabled = vec![false; self.graph.edges.len()];
        for (i, r) in self.graph.rows.iter().enumerate() {
            let values = self.extras.as_ref().map_or(&[][..], |x| x.row(i));
            if !compiled.accepts(values) {
                disabled[r.id as usize] = true;
            }
        }
        Ok(disabled)
    }

    /// The graph without the edges `build` rejects (by edge id), cached under `key` with
    /// what the filter reads, and whether it was built now.
    pub fn filtered(
        &self,
        key: &str,
        build: impl FnOnce(&Self) -> Result<Filter, PgrError>,
    ) -> Result<(Arc<Constrained>, bool), PgrError> {
        {
            let mut cache = self.constrained.lock_unpoisoned();
            if let Some(i) = cache.iter().position(|(k, _, _)| k == key) {
                cache[i..].rotate_left(1);
                return Ok((Arc::clone(&cache[cache.len() - 1].2), false));
            }
        }
        let start = Instant::now();
        let Filter {
            disabled,
            reads,
            grades,
            rules_checked,
            unused_rules,
        } = build(self)?;
        let mut graph = self.graph.graph.without_edges(&disabled);
        if let Some(penalties) = grades.as_ref().and_then(|g| g.penalties.as_ref()) {
            graph = graph.with_penalties(penalties);
        }
        let c = Arc::new(Constrained {
            graph,
            disabled,
            grades,
            rules_checked,
            unused_rules,
            hierarchy: OnceLock::new(),
            build: start.elapsed(),
        });
        let mut cache = self.constrained.lock_unpoisoned();
        if cache.len() >= CONSTRAINED_CACHE {
            cache.remove(0);
        }
        cache.push((key.to_owned(), reads, Arc::clone(&c)));
        Ok((c, true))
    }

    /// The results kept of the rule with this key (see [`Network::keep_rule`]).
    pub(crate) fn rule(&self, key: &str) -> Option<Arc<RuleResults>> {
        let mut cache = self.rule_results.lock_unpoisoned();
        let i = cache.iter().position(|(k, _, _)| k == key)?;
        cache[i..].rotate_left(1);
        cache.last().map(|(_, _, r)| Arc::clone(r))
    }

    /// Keeps what one rule says of every edge, for another choice of rules or other penalties.
    pub(crate) fn keep_rule(&self, key: String, reads: FilterReads, results: Arc<RuleResults>) {
        let mut cache = self.rule_results.lock_unpoisoned();
        if cache.len() >= RULE_CACHE {
            cache.remove(0);
        }
        cache.push((key, reads, results));
    }

    /// Roughly how many bytes the filtered graphs and the results of single rules take.
    fn filter_bytes(&self) -> usize {
        let filters = self.constrained.lock_unpoisoned();
        let rules = self.rule_results.lock_unpoisoned();
        filters
            .iter()
            .map(|(_, _, c)| c.approx_bytes())
            .chain(rules.iter().map(|(_, _, r)| r.approx_bytes()))
            .sum()
    }

    /// Drops the filtered graphs used longest ago, but `keep` of them, and then the results of
    /// single rules, until `bytes` are freed; how many were.
    fn drop_filters(&self, bytes: usize, keep: usize) -> usize {
        let mut filters = self.constrained.lock_unpoisoned();
        let mut freed = 0;
        while freed < bytes && filters.len() > keep {
            freed += filters.remove(0).2.approx_bytes();
        }
        let mut rules = self.rule_results.lock_unpoisoned();
        while freed < bytes && !rules.is_empty() {
            freed += rules.remove(0).2.approx_bytes();
        }
        freed
    }

    /// Drops the filtered graphs a write of quads with `predicates` may change.
    fn forget_filters(&self, predicates: &HashSet<&str>) {
        self.constrained
            .lock_unpoisoned()
            .retain(|(_, reads, _)| !reads.affected_by(predicates));
        self.rule_results
            .lock_unpoisoned()
            .retain(|(_, reads, _)| !reads.affected_by(predicates));
    }

    /// The network's hierarchy customized for a constrained graph: the same shape, with the
    /// rejected arcs left out of the weights. Built on first use.
    pub fn constrained_hierarchy<'a>(&self, c: &'a Constrained) -> &'a Cch {
        c.hierarchy.get_or_init(|| {
            let mut h = self.hierarchy().clone();
            let ok = h.customize(&c.graph);
            debug_assert!(ok, "a subgraph fits the hierarchy");
            h
        })
    }

    /// The dense id of an edge, by its key: an IRI without brackets, or a literal's value.
    /// Built on first use (only restrictions need it).
    pub fn edge_id(&self, key: &str) -> Option<u32> {
        self.names
            .edge_ids
            .get_or_init(|| {
                let mut ids = HashMap::with_capacity(self.graph.edges.len());
                for (i, e) in self.graph.edges.iter().enumerate() {
                    if let Some(k) = edge_key(e) {
                        ids.entry(k.to_owned()).or_insert(i as u32);
                    }
                }
                ids
            })
            .get(key)
            .copied()
    }
}

/// A vertex or edge term as [`Network::save`] wrote it (`Term::to_string`). Most are IRIs,
/// written by this program, so they are taken as they are instead of going through the
/// N-Triples parser, which dominates reading a large network otherwise.
fn saved_term(s: &str) -> Option<Term> {
    if let Some(iri) = s.strip_prefix('<').and_then(|s| s.strip_suffix('>'))
        && !iri.contains(['<', '>', '"', ' ', '\\'])
    {
        return Some(oxigraph::model::NamedNode::new_unchecked(iri).into());
    }
    s.parse::<Term>().ok()
}

/// The version of the saved network format, part of the file name.
const FORMAT: u8 = 2;

/// Removes the saved networks in `dir` whose path `remove` accepts.
fn remove_networks(dir: &std::path::Path, remove: impl Fn(&PathBuf) -> bool) {
    if let Ok(files) = std::fs::read_dir(dir) {
        for f in files.flatten() {
            let path = f.path();
            if path.extension().is_some_and(|e| e == "net") && remove(&path) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u64).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn take_str(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let (len, rest) = bytes.split_at_checked(8)?;
    let len = usize::try_from(u64::from_le_bytes(len.try_into().ok()?)).ok()?;
    let (s, rest) = rest.split_at_checked(len)?;
    Some((std::str::from_utf8(s).ok()?, rest))
}

/// How an edge is named in a restriction.
pub(crate) fn edge_key(t: &Term) -> Option<&str> {
    match t {
        Term::NamedNode(n) => Some(n.as_str()),
        Term::Literal(l) => Some(l.value()),
        _ => None,
    }
}

pub(crate) fn number(t: &Term) -> Option<f64> {
    match t {
        Term::Literal(l) => l.value().parse().ok(),
        _ => None,
    }
}

/// Edge-set key (sub-select algebra or network IRI) and `directed` flag.
type CacheKey = (String, bool);

#[derive(Debug)]
struct Cached {
    generation: u64,
    /// Whether a write changed what the edge query reads: the network is only there to be
    /// renewed from (see [`Network::renew`]).
    stale: bool,
    network: Arc<Network>,
    /// The predicates the edge query reads; `None` if it can read any.
    reads: Option<BTreeSet<String>>,
    /// A named network (`tt:network`): never evicted for the memory budget.
    pinned: bool,
    /// Roughly how many bytes the network took when it was built.
    bytes: usize,
    /// When the network was last used, as a tick of [`NetworkCache::clock`].
    used: AtomicU64,
}

impl Cached {
    /// Roughly how many bytes the network and its filtered graphs take.
    fn total(&self) -> usize {
        self.bytes + self.network.filter_bytes()
    }
}

/// Roughly how many bytes a term takes in memory.
fn term_bytes(t: &Term) -> usize {
    std::mem::size_of::<Term>()
        + match t {
            Term::NamedNode(n) => n.as_str().len(),
            Term::BlankNode(b) => b.as_str().len(),
            Term::Literal(l) => l.value().len() + 16,
            #[allow(unreachable_patterns)]
            _ => 64,
        }
}

impl Network {
    /// Roughly how many bytes the network takes in memory (without the hierarchy and the
    /// filtered graphs built later).
    pub fn approx_bytes(&self) -> usize {
        let g = &self.graph;
        // Vertex terms are held twice: in the list and as keys of the id map.
        g.graph.approx_bytes()
            + g.vertices
                .iter()
                .map(|t| 2 * term_bytes(t) + 8)
                .sum::<usize>()
            + g.edges.iter().map(term_bytes).sum::<usize>()
            + g.rows.len() * std::mem::size_of::<tripletrail_routing::EdgeRow>()
            + self.capacities.as_ref().map_or(0, |c| c.len() * 16)
            + self.geoms.as_ref().map_or(0, |gs| {
                gs.iter()
                    .map(|t| t.as_deref().map_or(8, term_bytes))
                    .sum::<usize>()
            })
    }
}

/// The predicates a pattern reads, or `None` if it can read any predicate (a variable or
/// negated property set in predicate position, or a `SERVICE` call).
pub fn predicates_read(pattern: &GraphPattern) -> Option<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    pattern_reads(pattern, &mut out).then_some(out)
}

fn pattern_reads(p: &GraphPattern, out: &mut BTreeSet<String>) -> bool {
    match p {
        GraphPattern::Bgp { patterns } => patterns.iter().all(|t| match &t.predicate {
            NamedNodePattern::NamedNode(n) => {
                out.insert(n.as_str().to_owned());
                true
            }
            NamedNodePattern::Variable(_) => false,
        }),
        GraphPattern::Path { path, .. } => path_reads(path, out),
        GraphPattern::Join { left, right }
        | GraphPattern::Lateral { left, right }
        | GraphPattern::Union { left, right }
        | GraphPattern::Minus { left, right } => {
            pattern_reads(left, out) && pattern_reads(right, out)
        }
        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => {
            pattern_reads(left, out)
                && pattern_reads(right, out)
                && expression.as_ref().is_none_or(|e| expression_reads(e, out))
        }
        GraphPattern::Filter { expr, inner } => {
            expression_reads(expr, out) && pattern_reads(inner, out)
        }
        GraphPattern::Extend {
            inner, expression, ..
        } => pattern_reads(inner, out) && expression_reads(expression, out),
        GraphPattern::OrderBy { inner, expression } => {
            pattern_reads(inner, out)
                && expression.iter().all(|e| match e {
                    OrderExpression::Asc(e) | OrderExpression::Desc(e) => expression_reads(e, out),
                })
        }
        GraphPattern::Group {
            inner, aggregates, ..
        } => {
            pattern_reads(inner, out)
                && aggregates.iter().all(|(_, a)| match a {
                    AggregateExpression::CountSolutions { .. } => true,
                    AggregateExpression::FunctionCall { expr, .. } => expression_reads(expr, out),
                })
        }
        GraphPattern::Graph { inner, .. }
        | GraphPattern::Project { inner, .. }
        | GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. } => pattern_reads(inner, out),
        GraphPattern::Values { .. } => true,
        GraphPattern::Service { .. } => false,
    }
}

fn path_reads(p: &PropertyPathExpression, out: &mut BTreeSet<String>) -> bool {
    match p {
        PropertyPathExpression::NamedNode(n) => {
            out.insert(n.as_str().to_owned());
            true
        }
        PropertyPathExpression::Reverse(p)
        | PropertyPathExpression::ZeroOrMore(p)
        | PropertyPathExpression::OneOrMore(p)
        | PropertyPathExpression::ZeroOrOne(p)
        | PropertyPathExpression::Bounded { path: p, .. } => path_reads(p, out),
        PropertyPathExpression::Sequence(a, b) | PropertyPathExpression::Alternative(a, b) => {
            path_reads(a, out) && path_reads(b, out)
        }
        PropertyPathExpression::NegatedPropertySet(_) => false,
    }
}

fn expression_reads(e: &Expression, out: &mut BTreeSet<String>) -> bool {
    match e {
        Expression::NamedNode(_)
        | Expression::Literal(_)
        | Expression::Variable(_)
        | Expression::Bound(_) => true,
        Expression::Or(a, b)
        | Expression::And(a, b)
        | Expression::Equal(a, b)
        | Expression::SameTerm(a, b)
        | Expression::Greater(a, b)
        | Expression::GreaterOrEqual(a, b)
        | Expression::Less(a, b)
        | Expression::LessOrEqual(a, b)
        | Expression::Add(a, b)
        | Expression::Subtract(a, b)
        | Expression::Multiply(a, b)
        | Expression::Divide(a, b) => expression_reads(a, out) && expression_reads(b, out),
        Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
            expression_reads(a, out)
        }
        Expression::In(a, list) => {
            expression_reads(a, out) && list.iter().all(|e| expression_reads(e, out))
        }
        Expression::If(a, b, c) => {
            expression_reads(a, out) && expression_reads(b, out) && expression_reads(c, out)
        }
        Expression::Coalesce(list) | Expression::FunctionCall(_, list) => {
            list.iter().all(|e| expression_reads(e, out))
        }
        Expression::Exists(p) => pattern_reads(p, out),
    }
}

/// Built networks, reused until the store changes.
///
/// Runtime edge queries are keyed by the algebra of their sub-select, named networks by IRI;
/// both by the `directed` flag. Any write to the store must call [`NetworkCache::invalidate`],
/// or [`NetworkCache::invalidate_for`] with the predicates it changed.
///
/// With [`NetworkCache::persistent`], built networks (and their contraction hierarchies) are
/// also saved to a directory, so a restarted server reuses them. A generation counter, saved in
/// the same directory and advanced by [`NetworkCache::invalidate`], tells current files from
/// stale ones. It only works if every write to the store goes through something that calls
/// `invalidate` (as [`tripletrail::Engine`](../tripletrail/struct.Engine.html) does).
#[derive(Debug)]
pub struct NetworkCache {
    generation: AtomicU64,
    entries: Mutex<HashMap<CacheKey, Cached>>,
    /// The networks being built or read from disk now, by a number of their own. Locked after
    /// `entries`.
    builds: Mutex<HashMap<u64, Building>>,
    /// Stale networks that had a hierarchy, kept until their key is built again so the new
    /// network can reuse the hierarchy (see [`Network::adopt_hierarchy`]).
    previous: Mutex<HashMap<CacheKey, Arc<Network>>>,
    dir: Option<PathBuf>,
    /// The generation last written to the generation file in `dir`.
    saved_generation: AtomicU64,
    /// Whether `dir` may hold network files. Writes check it, so that with no network on
    /// disk they neither write the generation file nor list the directory (#709): the
    /// generation file is only brought up to date before a network is saved.
    files: Arc<AtomicBool>,
    /// Most bytes the networks built from inline edge sub-selects may take together; the
    /// least recently used are dropped past it. `usize::MAX` for no limit.
    budget: AtomicUsize,
    /// Ticks once per lookup, to tell which network was used last.
    clock: AtomicU64,
}

/// The default [`NetworkCache::set_budget`]: 2 GiB.
pub const DEFAULT_NETWORK_BUDGET: usize = 2 << 30;

/// The budget new caches start with (see [`NetworkCache::set_default_budget`]).
static DEFAULT_BUDGET: AtomicUsize = AtomicUsize::new(DEFAULT_NETWORK_BUDGET);

const GENERATION_FILE: &str = "generation";

impl Default for NetworkCache {
    fn default() -> Self {
        Self {
            generation: AtomicU64::new(0),
            entries: Mutex::default(),
            builds: Mutex::default(),
            previous: Mutex::default(),
            dir: None,
            saved_generation: AtomicU64::new(0),
            files: Arc::default(),
            budget: AtomicUsize::new(DEFAULT_BUDGET.load(Ordering::Relaxed)),
            clock: AtomicU64::new(0),
        }
    }
}

impl NetworkCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets how many bytes the networks built from inline edge sub-selects may take
    /// together (`usize::MAX` for no limit); past it, the least recently used are dropped.
    /// Named networks (`tt:network`) are kept whatever their size. The network a query
    /// has just built is kept too, even alone over the budget.
    pub fn set_budget(&self, bytes: usize) {
        self.budget.store(bytes, Ordering::Relaxed);
        let mut entries = self.entries.lock_unpoisoned();
        self.evict(&mut entries, None);
    }

    /// The budget caches created from now on start with ([`DEFAULT_NETWORK_BUDGET`] unless
    /// changed), e.g. set once by a server for every dataset it opens.
    pub fn set_default_budget(bytes: usize) {
        DEFAULT_BUDGET.store(bytes, Ordering::Relaxed);
    }

    /// The budget of [`NetworkCache::set_budget`].
    pub fn budget(&self) -> usize {
        self.budget.load(Ordering::Relaxed)
    }

    /// Roughly how many bytes the cached networks built from inline sub-selects take, with
    /// their filtered graphs.
    pub fn unpinned_bytes(&self) -> usize {
        self.entries
            .lock_unpoisoned()
            .values()
            .filter(|c| !c.pinned)
            .map(Cached::total)
            .sum()
    }

    /// Roughly how many bytes all cached networks take, named ones included, and the stale
    /// ones kept for their contraction hierarchy (counted once if also cached).
    pub fn bytes(&self) -> usize {
        let entries = self.entries.lock_unpoisoned();
        let cached: usize = entries.values().map(Cached::total).sum();
        let stale: usize = self
            .previous
            .lock_unpoisoned()
            .values()
            .filter(|n| !entries.values().any(|c| Arc::ptr_eq(&c.network, n)))
            .map(|n| n.approx_bytes())
            .sum();
        cached + stale
    }

    /// How many networks are cached.
    pub fn len(&self) -> usize {
        self.entries.lock_unpoisoned().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Makes room for a filtered graph just added to `network`.
    pub(crate) fn fit(&self, network: &Network) {
        let mut entries = self.entries.lock_unpoisoned();
        let key = entries
            .iter()
            .find(|(_, c)| std::ptr::eq(&*c.network, network))
            .map(|(k, _)| k.clone());
        if key.is_some() {
            self.evict(&mut entries, key.as_ref());
        }
    }

    /// Drops the least recently used unpinned networks, except `keep`, until those left and
    /// the filtered graphs of all fit in the budget; then filtered graphs, except the last
    /// used of `keep`.
    fn evict(&self, entries: &mut HashMap<CacheKey, Cached>, keep: Option<&CacheKey>) {
        let budget = self.budget.load(Ordering::Relaxed);
        let mut total: usize = entries
            .values()
            .map(|c| {
                if c.pinned {
                    c.network.filter_bytes()
                } else {
                    c.total()
                }
            })
            .sum();
        if total <= budget {
            return;
        }
        let mut order: Vec<(u64, CacheKey, usize)> = entries
            .iter()
            .filter(|(k, c)| !c.pinned && Some(*k) != keep)
            .map(|(k, c)| (c.used.load(Ordering::Relaxed), k.clone(), c.total()))
            .collect();
        order.sort_unstable_by_key(|(used, _, _)| *used);
        for (_, key, bytes) in order {
            if total <= budget {
                break;
            }
            if let Some(c) = entries.remove(&key) {
                total -= bytes;
                if let Some(p) = &c.network.file {
                    let _ = std::fs::remove_file(&p.path);
                }
            }
        }
        let mut left: Vec<(&CacheKey, &Cached)> = entries.iter().collect();
        left.sort_unstable_by_key(|(_, c)| c.used.load(Ordering::Relaxed));
        for (key, c) in left {
            let least = usize::from(Some(key) == keep);
            total -= total.min(c.network.drop_filters(total.saturating_sub(budget), least));
        }
    }

    /// The directory networks are kept in, if any: other derived data of the dataset (such
    /// as vector graphs) is kept there too.
    pub fn dir(&self) -> Option<&std::path::Path> {
        self.dir.as_deref()
    }

    /// A cache that also keeps networks in `dir` (created if needed).
    pub fn persistent(dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        let generation = std::fs::read_to_string(dir.join(GENERATION_FILE))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        Ok(Self {
            generation: AtomicU64::new(generation),
            dir: Some(dir),
            saved_generation: AtomicU64::new(generation),
            // Files from an earlier run may be there.
            files: Arc::new(AtomicBool::new(true)),
            ..Self::default()
        })
    }

    /// Drops the cached networks whose edge query reads one of `predicates` (or could read
    /// any predicate), and keeps the others; call after a write that changed only quads with
    /// these predicates.
    ///
    /// `generation`: the [`tripletrail_store::Store::generation`] the write's commit made, if
    /// known. A network that the write may change is then kept too when it can be renewed, but
    /// not used before that.
    pub fn invalidate_for(&self, predicates: &HashSet<&str>, generation: Option<u64>) {
        let commit = generation;
        let mut entries = self.entries.lock_unpoisoned();
        for build in self.builds.lock_unpoisoned().values_mut() {
            if !unread(build.reads.as_ref(), predicates) {
                build.stale = build.stale.max(match commit {
                    Some(_) => Stale::Renewable,
                    None => Stale::Dropped,
                });
            }
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        // Taken before the generation file is written, so a network saved meanwhile sets
        // it again and is removed by a later write.
        let files = self.dir.is_some() && self.files.swap(false, Ordering::SeqCst);
        if files {
            self.save_generation(generation);
        }
        let mut previous = self.previous.lock_unpoisoned();
        entries.retain(|key, c| {
            let current = c.generation + 1 == generation;
            let same = unread(c.reads.as_ref(), predicates);
            // A stale network keeps its place, without its file, to be renewed when it is next
            // asked for.
            c.stale |= !same;
            let keep = current && (!c.stale || (commit.is_some() && c.network.source.is_some()));
            if keep {
                c.generation = generation;
                if !c.stale {
                    c.network.set_generation(generation);
                }
                if let (true, Some(commit)) = (same, commit) {
                    c.network.passed(commit);
                }
                c.network.forget_filters(predicates);
            } else if c.network.has_hierarchy() {
                previous.insert(key.clone(), Arc::clone(&c.network));
            }
            keep
        });
        drop(previous);
        if let Some(dir) = &self.dir
            && files
        {
            let kept: HashSet<&PathBuf> = entries
                .values()
                .filter(|c| !c.stale)
                .filter_map(|c| c.network.file.as_ref().map(|p| &p.path))
                .collect();
            if !kept.is_empty() {
                self.files.store(true, Ordering::SeqCst);
            }
            remove_networks(dir, |p| !kept.contains(p));
        }
    }

    /// Writes `generation` to the generation file. Networks saved with an older one are
    /// not read again.
    fn save_generation(&self, generation: u64) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::write(dir.join(GENERATION_FILE), generation.to_string());
            self.saved_generation.store(generation, Ordering::SeqCst);
        }
    }

    /// Drops every cached network; call after any change to the data.
    pub fn invalidate(&self) {
        let (generation, stale) = {
            let mut entries = self.entries.lock_unpoisoned();
            for build in self.builds.lock_unpoisoned().values_mut() {
                build.stale = Stale::Dropped;
            }
            let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            (generation, std::mem::take(&mut *entries))
        };
        self.previous.lock_unpoisoned().extend(
            stale
                .into_iter()
                .filter(|(_, c)| c.network.has_hierarchy())
                .map(|(k, c)| (k, c.network)),
        );
        if let Some(dir) = &self.dir
            && self.files.swap(false, Ordering::SeqCst)
        {
            // Advance the saved generation first, so a crash cannot leave stale files current.
            self.save_generation(generation);
            remove_networks(dir, |_| true);
        }
    }

    /// The cached network for `key`, or one made by `build`, which gets the cached network that
    /// writes made stale, if there is one to renew (see [`Network::renew`]). `reads` are the predicates its
    /// edge query reads (see [`predicates_read`]), so that writes to other predicates keep it.
    /// A `pinned` network (a named one) is never dropped for the memory budget.
    ///
    /// Writes that come while the network is built keep it out of the cache only when they
    /// change a predicate that the edge query reads (#2060).
    pub fn get_or_build(
        &self,
        key: String,
        directed: bool,
        reads: Option<BTreeSet<String>>,
        pinned: bool,
        build: impl FnOnce(Option<&Network>) -> Result<Renewed, PgrError>,
    ) -> Result<(Arc<Network>, bool), PgrError> {
        let tick = self.clock.fetch_add(1, Ordering::Relaxed);
        let (generation, registered, stale) = {
            let entries = self.entries.lock_unpoisoned();
            // Read under the lock: a write moves it and the kept networks along together.
            let generation = self.generation.load(Ordering::SeqCst);
            let cached = entries
                .get(&(key.clone(), directed))
                .filter(|c| c.generation == generation);
            if let Some(c) = cached {
                c.used.store(tick, Ordering::Relaxed);
                if !c.stale {
                    return Ok((Arc::clone(&c.network), true));
                }
            }
            let stale = cached.map(|c| Arc::clone(&c.network));
            // From here on, writes say whether they make the network stale.
            let registered = Registered::new(self, tick, reads.clone());
            (generation, registered, stale)
        };
        let persisted = self.dir.as_ref().map(|dir| {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            // With the file format's version: files of another format are not read.
            (&key, directed, FORMAT).hash(&mut h);
            Persisted {
                path: dir.join(format!("{:016x}.net", h.finish())),
                key: key.clone(),
                directed,
                files: Arc::clone(&self.files),
            }
        });
        let loaded = persisted
            .clone()
            .filter(|_| stale.is_none())
            .and_then(|p| Network::load(p, generation));
        let from_file = loaded.is_some();
        let mut network = match loaded {
            Some(network) => network,
            None => {
                let mut network = match (build(stale.as_deref())?, &stale) {
                    (Renewed::Changed(network), _) => *network,
                    (Renewed::Same, Some(same)) => {
                        let mut entries = self.entries.lock_unpoisoned();
                        if let Some(c) = entries.get_mut(&(key, directed))
                            && Arc::ptr_eq(&c.network, same)
                        {
                            c.stale = registered.stale() != Stale::No;
                        }
                        return Ok((Arc::clone(same), true));
                    }
                    (Renewed::Same, None) => {
                        return Err(PgrError::Request("no network to renew".into()));
                    }
                };
                let previous = self
                    .previous
                    .lock_unpoisoned()
                    .remove(&(key.clone(), directed));
                if let Some(old) = stale.or(previous) {
                    network.adopt_hierarchy(&old);
                }
                network
            }
        };
        // Under the lock, so an invalidation cannot slip in between the check and the insert.
        let mut entries = self.entries.lock_unpoisoned();
        let now = self.generation.load(Ordering::SeqCst);
        let stale = registered.stale();
        if stale == Stale::Dropped || (stale == Stale::Renewable && network.source.is_none()) {
            network.generation = AtomicU64::new(generation);
            // Its file is gone, or another network's by now.
            network.file = None;
            return Ok((Arc::new(network), from_file));
        }
        network.generation = AtomicU64::new(now);
        // A write since the file was read has removed it: it is written again.
        if stale == Stale::Renewable || network.stats.renewed.is_some() {
            // Not saved: a network is written whole, which takes longer than a write should
            // cost. After a restart it is built again.
            network.file = None;
        } else if !from_file || now != generation {
            if persisted.is_some() && self.saved_generation.load(Ordering::SeqCst) != now {
                // Brought up to date only now (see `files`): a network saved with the
                // current generation must be read back after a restart.
                self.save_generation(now);
            }
            network.file = persisted;
            network.save();
        }
        let network = Arc::new(network);
        let k = (key, directed);
        entries.insert(
            k.clone(),
            Cached {
                generation: now,
                stale: stale != Stale::No,
                network: Arc::clone(&network),
                reads,
                pinned,
                bytes: network.approx_bytes(),
                used: AtomicU64::new(tick),
            },
        );
        self.evict(&mut entries, Some(&k));
        Ok((network, from_file))
    }
}

/// Whether a write of `predicates` changes nothing that an edge query reading `reads` sees.
fn unread(reads: Option<&BTreeSet<String>>, predicates: &HashSet<&str>) -> bool {
    reads.is_some_and(|r| r.iter().all(|p| !predicates.contains(p.as_str())))
}

/// A network that is being built.
#[derive(Debug)]
struct Building {
    /// The predicates its edge query reads; `None` if it can read any.
    reads: Option<BTreeSet<String>>,
    /// Whether a write changed one of them since the build began.
    stale: Stale,
}

/// What the writes during a build mean for the network it makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stale {
    No,
    /// They changed what it reads: it has to be renewed before it is used again.
    Renewable,
    /// What they changed is not known: it is not kept.
    Dropped,
}

/// A [`Building`] in [`NetworkCache::builds`], taken out when the build ends or fails.
struct Registered<'a> {
    cache: &'a NetworkCache,
    number: u64,
}

impl<'a> Registered<'a> {
    /// To be called with the cache's entries locked.
    fn new(cache: &'a NetworkCache, number: u64, reads: Option<BTreeSet<String>>) -> Self {
        let build = Building {
            reads,
            stale: Stale::No,
        };
        cache.builds.lock_unpoisoned().insert(number, build);
        Self { cache, number }
    }

    /// To be called with the cache's entries locked, so that the answer stays true.
    fn stale(&self) -> Stale {
        self.cache
            .builds
            .lock_unpoisoned()
            .get(&self.number)
            .map_or(Stale::Dropped, |b| b.stale)
    }
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        self.cache.builds.lock_unpoisoned().remove(&self.number);
    }
}

/// Every term's position when the terms are sorted by their N-Triples text.
pub(crate) fn text_ranks(terms: &[Term]) -> Vec<u32> {
    let keys: Vec<String> = terms.iter().map(Term::to_string).collect();
    let mut order: Vec<u32> = (0..terms.len() as u32).collect();
    order.sort_unstable_by(|&a, &b| keys[a as usize].cmp(&keys[b as usize]));
    let mut rank = vec![0; terms.len()];
    for (i, v) in order.into_iter().enumerate() {
        rank[v as usize] = i as u32;
    }
    rank
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads(q: &str) -> Option<Vec<String>> {
        let Ok(spargebra::Query::Select { pattern, .. }) =
            spargebra::SparqlParser::new().parse_query(q)
        else {
            panic!("{q}")
        };
        predicates_read(&pattern).map(|r| r.into_iter().collect())
    }

    #[test]
    fn unions_split_into_branches() {
        let pattern = |q: &str| {
            let Ok(spargebra::Query::Select { pattern, .. }) =
                spargebra::SparqlParser::new().parse_query(q)
            else {
                panic!("{q}")
            };
            pattern
        };
        let parts = union_branches(&pattern(
            "SELECT ?id WHERE { { ?id <http://e/a> 1 } UNION { ?id <http://e/b> 2 } UNION { ?id <http://e/c> 3 } }",
        ));
        assert_eq!(parts.len(), 3);
        assert!(
            parts.iter().all(
                |p| matches!(p, GraphPattern::Project { variables, .. } if variables.len() == 1)
            )
        );
        // DISTINCT over the union is not the concatenation of its branches.
        let distinct = pattern(
            "SELECT DISTINCT ?id WHERE { { ?id <http://e/a> 1 } UNION { ?id <http://e/b> 2 } }",
        );
        assert_eq!(union_branches(&distinct).len(), 1);
    }

    #[test]
    fn predicates_of_edge_queries() {
        assert_eq!(
            reads(
                "PREFIX ex: <http://e/> SELECT * WHERE { ?e a ex:E ; ex:from/ex:id ?s .
                 OPTIONAL { ?e ex:back ?r } FILTER NOT EXISTS { ?e ex:closed true }
                 BIND(IF(EXISTS { ?e ex:slow ?x }, 2, 1) AS ?f) }"
            ),
            Some(
                [
                    "http://e/back",
                    "http://e/closed",
                    "http://e/from",
                    "http://e/id",
                    "http://e/slow",
                    "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
                ]
                .map(String::from)
                .to_vec()
            )
        );
        assert_eq!(reads("SELECT * WHERE { ?s ?p ?o }"), None);
        assert_eq!(reads("SELECT * WHERE { ?s !<http://e/a> ?o }"), None);
        assert_eq!(
            reads("SELECT * WHERE { SERVICE <http://e/s> { ?s <http://e/a> ?o } }"),
            None
        );
    }
}
