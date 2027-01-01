//! An RDF store wired with GeoSPARQL/PostGIS functions and pgRouting-style routing.
//!
//! Storage is the tripletrail store by default, or Oxigraph's store; queries run on Oxigraph's
//! evaluator, and spatial and routing features plug in through its custom function and SERVICE
//! hooks. Before evaluation, spatial FILTERs against a
//! constant geometry are rewritten to use a spatial index.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// What a library crate has to say goes through `tripletrail_geo::messages` (#2238).
#![cfg_attr(not(test), deny(clippy::print_stderr, clippy::print_stdout))]

mod aggregate;
mod argument_counts;
mod bind;
mod bindings;
mod computed_side;
pub use bind::{ParallelBindStats, parallel_bind_stats};
mod cache;
pub mod canon;
pub mod complexity;
mod cosine_order;
pub mod data_shapes;
mod direct;
mod graph_use;
mod graphdb;
pub use cache::{CacheStatus, ResultCacheStats};
pub use direct::IdSolutions;
#[doc(hidden)]
pub use direct::with_answer_cells;
pub use graph_use::graphs_named;
pub use hints::{Hints, without_defines};
pub mod bind_join;
mod count;
mod equality;
#[cfg(feature = "geoparquet")]
pub mod geoparquet;
pub mod hints;
mod hnsw;
mod idstring;
mod idtree;
mod idvalue;
mod index_writes;
pub mod language;
mod lateral_scope;
mod measures;
pub mod messages;
mod misspelt;
#[doc(hidden)]
pub use idtree::id_path_edges_read;
pub use misspelt::nearest_name;
mod one_graph;
mod owltime;
pub use measures::warmed as measures_warmed;
pub mod path;
mod plan;
mod profile;
pub mod propfn;
mod range;
pub use range::RangeWarmUp;
pub mod blocked;
#[cfg(feature = "remote-service")]
mod own_address;
#[cfg(feature = "remote-service")]
pub mod remote;
mod row_rules;
mod rows;
pub mod shapes;
mod st_service;
pub mod statagg;
mod statistics;
pub mod temporal;
pub mod text;
mod text_build;
mod topk;
pub mod ttfn;
pub mod udf;
mod validate;
pub mod validity;
pub mod vector;
pub mod why_empty;
pub mod window;
mod write_check;
pub mod xfn;
mod zero_length;
pub use profile::{
    ClassProfile, DatasetProfile, GeometryPath, MAX_LINKS_PER_NODE, ProfileOptions, PropertyProfile,
};
pub use statistics::{DatasetStatistics, GraphStatistics, PropertyStatistics};
pub use validate::InferOptions;
pub use write_check::{AddedViolation, AddedViolations, SeenViolation, WriteRefused, WriteShapes};

pub use path::{PATH_SERVICE, PathError, PathService};
pub use st_service::{ST_SERVICE, ST_SERVICE_FUNCTIONS, StError, StService};
pub use window::{WINDOW_SERVICE, WindowError, WindowService};

use index_writes::IndexChanges;
use oxigraph::io::RdfParser;
use oxigraph::model::{
    GraphName, GraphNameRef, NamedNode, NamedOrBlankNode, NamedOrBlankNodeRef, Quad,
};
use oxigraph::model::{NamedNodeRef, Term};
use oxigraph::sparql::{
    CancellationToken, QueryDataset, QueryResults, QuerySolutionIter, SparqlEvaluator, Variable,
};
use oxigraph::store::Store;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use tripletrail_geo::sync::LockUnpoisoned;
use tripletrail_pgr::{NetworkCache, PGR_SERVICE, PgrService};
use tripletrail_spatial::{
    IndexedPredicates, RewriteStats, SavedIndex, SpatialContext, SpatialIndex, rewrite_query,
};
use tripletrail_store::{Dataset, DatasetError, GraphSelector, Planned, Snapshot, SubSelects};

const AS_WKT: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.opengis.net/ont/geosparql#asWKT");
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use tripletrail_fx as fx;
use tripletrail_fx::{FxConfig, FxService};
pub use tripletrail_geo as geo;
pub use tripletrail_pgr as pgr;
pub use tripletrail_shacl as shacl;
pub use tripletrail_spatial as spatial;
pub use tripletrail_store as store;
pub use tripletrail_store::GraphChanges;

/// Sets, for the whole process, the memory in bytes that one query's intermediate rows may
/// take (#479, #476): the joins on term ids ([`store::set_join_memory`]; past it the query is
/// evaluated row by row) and the rows each hash join of the evaluator holds (past it the
/// query fails). Without a call, or with 0, id joins take up to 1 GiB and the evaluator has
/// no limit.
pub fn set_query_memory(bytes: usize) {
    // 0: back to no limit, the id joins' default.
    store::set_join_memory(bytes);
    spareval::set_build_memory(bytes);
}

/// What [`Engine::write_quads`] empties before it writes.
#[derive(Clone, Copy, Debug)]
pub enum Replace<'a> {
    Nothing,
    /// One graph.
    Graph(GraphNameRef<'a>),
    /// Every graph.
    All,
}

/// Sets, for the whole process, whether a hash join without keys, or whose keys take few
/// distinct values, looks its basic graph pattern side up once per row of the other side
/// when every such row binds a variable of it, such as an IRI made by `BIND` (#494): a
/// safety net for plans that would otherwise build a product. Off by default.
pub fn set_lookup_joins(on: bool) {
    spareval::set_lookup_joins(on);
}
pub use oxigraph;
#[doc(hidden)]
pub use row_rules::INFERRED_GRAPH;
pub use row_rules::set_background_row_rules_limit;
pub use row_rules::{
    ANONYMOUS, NEEDS_ENTERPRISE, REQUESTING_AGENT, ResourceExplained, RowCompiler, RowRule,
    RowRules, RowShapes, check_row_shapes, depends_on_agent, install_row_compiler,
    row_policies_available,
};
pub use tripletrail_store::{BlankNodes, RowFilter};

/// A query parsed once by [`Engine::prepare_query`], run by [`Engine::query_prepared`].
#[derive(Clone, Debug)]
pub struct PreparedQuery {
    query: spargebra::Query,
    hints: Hints,
    /// The text and base IRI, to parse again when the validity declarations (#302) change.
    text: String,
    base_iri: Option<String>,
    /// The validity declarations it was parsed with, and the time offset (which the
    /// rewrite of `tt:validAt` writes into the query).
    validity: Arc<Vec<validity::Declaration>>,
    offset: i64,
}

impl PreparedQuery {
    /// The variables the query selects: those [`Engine::query_prepared`] can bind.
    pub fn variables(&self) -> Vec<Variable> {
        use spargebra::algebra::GraphPattern as P;
        let spargebra::Query::Select { pattern, .. } = &self.query else {
            return Vec::new();
        };
        let mut pattern = pattern;
        loop {
            match pattern {
                P::Slice { inner, .. } | P::Distinct { inner } | P::Reduced { inner } => {
                    pattern = inner
                }
                P::Project { variables, .. } => return variables.clone(),
                _ => return Vec::new(),
            }
        }
    }
}

/// Options of [`Engine::query_with_options`].
#[derive(Clone, Debug, Default)]
pub struct QueryOptions {
    /// The dataset to evaluate on, replacing the query's own `FROM` and `FROM NAMED`.
    pub dataset: Option<QueryDataset>,
    /// Variables bound to these values before evaluation (IRIs and literals): each is
    /// replaced by its value wherever the query reads it, and a selected one returns it. A
    /// variable the query does not use, or binds itself, is an error (#1522).
    pub substitutions: Vec<(Variable, Term)>,
    /// Whether `substitutions` also reach a sub-select that does not select the variable, as
    /// on RDF4J (#2285). Without it such a sub-select has a variable of its own by that name.
    pub substitute_in_sub_selects: bool,
    /// The base IRI relative IRIs in the query resolve against (the query's own `BASE` still
    /// wins).
    pub base_iri: Option<String>,
    /// Only these graphs may be read (graph access, #201); `None` reads every graph. See
    /// [`ReadableGraphs`].
    pub readable: Option<ReadableGraphs>,
    /// What the query may not see of the data (row-level access rules, #202): every quad
    /// scan leaves the quads it hides out. The query is then evaluated without the rewrites
    /// and shortcuts that read the store's indexes or counts directly (the spatial rewrite
    /// reads a view of its index and evaluates its own queries on the filtered view), and
    /// without the result cache; a `SERVICE` is refused. Only on the tripletrail store: on
    /// Oxigraph's store the query is refused, never run without the filter.
    pub rows: Option<Arc<RowFilter>>,
    /// Row rules to compile and apply (#202): as `rows`, with the filter compiled from the
    /// same snapshot of the store the query reads, so a write in between is never shown
    /// unjudged.
    pub row_rules: Option<RowRules>,
}

/// The graphs a caller may read (graph access, #201). A query then sees, without `FROM`, the
/// union of these graphs as its default graph and the named ones as its named graphs; `FROM`,
/// `FROM NAMED` and [`QueryOptions::dataset`] only narrow that. Other graphs look empty. A
/// `SERVICE` is refused, since a service reads past the dataset. The spatial rewrite reads a
/// view of the spatial index holding only the geometries of these graphs (#203), made on
/// first use and kept until the next write; the rewrites that read the whole store (counts
/// from statistics, the range index, nearest neighbours) are left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadableGraphs {
    /// Whether the store's default graph is readable.
    pub default_graph: bool,
    /// The readable named graphs.
    pub named: Vec<NamedNode>,
}

impl ReadableGraphs {
    /// Whether `graph` may be read. [`tripletrail_store::STORED_DEFAULT_GRAPH`] names the
    /// store's default graph (#706).
    pub fn contains(&self, graph: GraphNameRef<'_>) -> bool {
        match graph {
            GraphNameRef::DefaultGraph => self.default_graph,
            GraphNameRef::NamedNode(n) if n.as_str() == tripletrail_store::STORED_DEFAULT_GRAPH => {
                self.default_graph
            }
            GraphNameRef::NamedNode(n) => self.named.iter().any(|m| m.as_ref() == n),
            GraphNameRef::BlankNode(_) => false,
        }
    }

    /// A key for what these graphs let a caller see. Anything cached from a read under
    /// access limits (a document, a tile, statistics) takes it as part of its key (#203), so
    /// callers with other grants never share an entry. The same graphs in another order give
    /// the same fingerprint.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut names: Vec<&str> = self.named.iter().map(NamedNode::as_str).collect();
        names.sort_unstable();
        names.dedup();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.default_graph.hash(&mut hasher);
        names.hash(&mut hasher);
        hasher.finish()
    }

    /// The dataset a query is evaluated on: `dataset` (the protocol's, else the query's own
    /// `FROM` and `FROM NAMED`) narrowed to these graphs.
    fn narrow(
        &self,
        query: &spargebra::Query,
        dataset: Option<&QueryDataset>,
    ) -> Result<QueryDataset, Error> {
        let pattern = match query {
            spargebra::Query::Select { pattern, .. }
            | spargebra::Query::Construct { pattern, .. }
            | spargebra::Query::Describe { pattern, .. }
            | spargebra::Query::Ask { pattern, .. } => pattern,
        };
        scoped_services_only(pattern, &query.to_string(), blocked::Limit::Graphs)?;
        let own = match query {
            spargebra::Query::Select { dataset, .. }
            | spargebra::Query::Construct { dataset, .. }
            | spargebra::Query::Describe { dataset, .. }
            | spargebra::Query::Ask { dataset, .. } => dataset.as_ref(),
        };
        let (default, named): (Option<Vec<GraphName>>, Option<Vec<NamedOrBlankNode>>) =
            match (dataset, own) {
                (Some(d), _) => (
                    d.default_graph_graphs().map(<[_]>::to_vec),
                    d.available_named_graphs().map(<[_]>::to_vec),
                ),
                (None, Some(own)) => (
                    Some(own.default.iter().cloned().map(GraphName::from).collect()),
                    // FROM without FROM NAMED: no named graphs.
                    Some(
                        own.named
                            .iter()
                            .flatten()
                            .cloned()
                            .map(NamedOrBlankNode::from)
                            .collect(),
                    ),
                ),
                (None, None) => (None, None),
            };
        let all = || {
            self.default_graph
                .then_some(GraphName::DefaultGraph)
                .into_iter()
                .chain(self.named.iter().cloned().map(GraphName::from))
                .collect::<Vec<_>>()
        };
        let default = match default {
            Some(graphs) => graphs
                .into_iter()
                .filter(|g| self.contains(g.as_ref()))
                .collect(),
            None => all(),
        };
        // Without `FROM NAMED`, a caller who may read the default graph reads it by its name
        // in `GRAPH` (#706), which `GRAPH ?g` does not list.
        let unlisted = if named.is_none() && self.default_graph {
            vec![NamedNode::new_unchecked(tripletrail_store::STORED_DEFAULT_GRAPH).into()]
        } else {
            Vec::new()
        };
        let named = match named {
            Some(graphs) => graphs
                .into_iter()
                .filter(|g| match g {
                    NamedOrBlankNode::NamedNode(n) => self.contains(n.as_ref().into()),
                    NamedOrBlankNode::BlankNode(_) => false,
                })
                .collect(),
            None => self.named.iter().cloned().map(Into::into).collect(),
        };
        let mut narrowed = QueryDataset::new();
        narrowed.set_default_graph(default);
        narrowed.set_available_named_graphs(named);
        narrowed.set_unlisted_named_graphs(unlisted);
        Ok(narrowed)
    }
}

/// The services a caller limited to some graphs may call: their sub-selects, and the edges
/// path search reads, then come from the caller's dataset (#203).
const SCOPED_SERVICES: [&str; 4] = [ST_SERVICE, WINDOW_SERVICE, PATH_SERVICE, PGR_SERVICE];

/// The parameters of the pgr or path service at `iri` that take a variable bound by the
/// pattern before the SERVICE (#785), as full IRIs in each
/// namespace they are read in (#1934), by the vertices they give (starts, ends),
/// and the vehicle of the pgr service (#952).
fn bound_parameters(iri: &str) -> Option<&'static [&'static [&'static str]]> {
    match iri {
        PGR_SERVICE => Some(&[
            &[
                "http://w3id.org/tripletrail/fn#start_vid",
                "http://w3id.org/tripletrail/pgr#start_vid",
                "http://w3id.org/tripletrail/rail#start_vid",
                "http://w3id.org/tripletrail/fn#root_vid",
                "http://w3id.org/tripletrail/pgr#root_vid",
                "http://w3id.org/tripletrail/rail#root_vid",
                "http://w3id.org/tripletrail/fn#root_vertex",
                "http://w3id.org/tripletrail/pgr#root_vertex",
                "http://w3id.org/tripletrail/rail#root_vertex",
            ],
            &[
                "http://w3id.org/tripletrail/fn#end_vid",
                "http://w3id.org/tripletrail/pgr#end_vid",
                "http://w3id.org/tripletrail/rail#end_vid",
            ],
            // One run per vehicle (#952).
            &[
                "http://w3id.org/tripletrail/fn#vehicle",
                "http://w3id.org/tripletrail/pgr#vehicle",
                "http://w3id.org/tripletrail/rail#vehicle",
            ],
        ]),
        PATH_SERVICE => Some(&[
            &["http://w3id.org/tripletrail/path#source"],
            &["http://w3id.org/tripletrail/path#target"],
        ]),
        _ => None,
    }
}

/// Refuses a `SERVICE` other than [`SCOPED_SERVICES`], and one of them called inside another
/// (the inner one would read the store). `text` is the query's text: every `SERVICE` in it
/// must be one found here, so one inside an `EXISTS` (not walked) is refused too.
fn scoped_services_only(
    pattern: &spargebra::algebra::GraphPattern,
    text: &str,
    limit: blocked::Limit,
) -> Result<(), Error> {
    use spargebra::algebra::GraphPattern as G;
    fn walk(p: &G, found: &mut usize) -> Result<(), ()> {
        match p {
            G::Service { name, inner, .. } => {
                let scoped = matches!(name, spargebra::term::NamedNodePattern::NamedNode(n)
                    if SCOPED_SERVICES.contains(&n.as_str()));
                if !scoped || inner.to_string().contains("SERVICE ") {
                    return Err(());
                }
                *found += 1;
                Ok(())
            }
            G::Bgp { .. } | G::Path { .. } | G::Values { .. } => Ok(()),
            G::Join { left, right }
            | G::LeftJoin { left, right, .. }
            | G::Union { left, right }
            | G::Minus { left, right }
            | G::Lateral { left, right } => {
                walk(left, found)?;
                walk(right, found)
            }
            G::Filter { inner, .. }
            | G::Graph { inner, .. }
            | G::Extend { inner, .. }
            | G::OrderBy { inner, .. }
            | G::Project { inner, .. }
            | G::Distinct { inner }
            | G::Reduced { inner }
            | G::Slice { inner, .. }
            | G::Group { inner, .. } => walk(inner, found),
        }
    }
    let mut found = 0;
    let refused = || {
        let limited = match limit {
            blocked::Limit::Graphs => "with access to only some graphs",
            blocked::Limit::Rows => "under row-level access rules",
        };
        let built_in = format!("{limited}, except st:, window:, path: and pgr:, not nested");
        limit.refusal(text, &built_in)
    };
    walk(pattern, &mut found).map_err(|()| refused())?;
    if text.matches("SERVICE ").count() != found {
        return Err(refused());
    }
    Ok(())
}

/// What an update changed (#1521): the quads it added and removed, net (a quad removed and
/// added again by the same request is neither), over all its operations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpdateCounts {
    pub added: u64,
    pub removed: u64,
}

impl UpdateCounts {
    fn of(changes: &tripletrail_store::Changes) -> Self {
        let (added, removed) = changes.counts();
        Self { added, removed }
    }
}

/// Options of [`Engine::update_with_options`]: what the SPARQL Protocol adds to an update.
#[derive(Clone, Debug, Default)]
pub struct UpdateOptions {
    /// The base IRI relative IRIs in the update resolve against (the update's own `BASE`
    /// still wins).
    pub base_iri: Option<String>,
    /// The protocol's `using-graph-uri` and `using-named-graph-uri`: the dataset of every
    /// `DELETE`/`INSERT … WHERE`. `None` keeps the update's own. An update with `USING` or
    /// `WITH` of its own and these is an error, as the protocol requires.
    pub using: Option<(Vec<NamedNode>, Vec<NamedNode>)>,
    /// Only these graphs may be read (graph access, #201): the `WHERE` of a
    /// `DELETE`/`INSERT` reads them only, its `USING` and `WITH` narrowed to them (without
    /// either, it reads the union of the readable named graphs). The spatial rewrite is left
    /// out and a `SERVICE` refused, as for queries.
    pub readable: Option<ReadableGraphs>,
    /// Only these graphs may be written (#201): an update that may change another graph is
    /// refused as a whole before it runs. A template with `GRAPH ?g`, `CLEAR`/`DROP` of
    /// `NAMED` or `ALL`, are refused too, since what they change is not known beforehand.
    pub writable: Option<ReadableGraphs>,
    /// Only these graphs may lose triples (#1520): the others of `writable` may be added to
    /// only. `DELETE DATA`, a `DELETE` template, `CLEAR` and `DROP` (so `COPY` and `MOVE`,
    /// which replace their target) of another graph refuse the update as a whole before it
    /// runs; so do a `GRAPH ?g` in a `DELETE` template and `CLEAR`/`DROP` of `NAMED` or `ALL`.
    /// `None`: those of `writable`.
    pub deletable: Option<ReadableGraphs>,
    /// Row rules (#202): the update reads and writes only what they let the caller see (see
    /// [`tripletrail_store::RowGuard`]). Only `INSERT DATA`, `DELETE DATA` and `DELETE`/`INSERT …
    /// WHERE` are taken; only on the tripletrail store.
    pub row_rules: Option<RowRules>,
    /// Variables of the `DELETE`/`INSERT … WHERE` operations bound to these values (IRIs and
    /// literals), as [`QueryOptions::substitutions`], in their templates too (#1522). The
    /// checks of `readable`, `writable` and `deletable` see the values.
    pub substitutions: Vec<(Variable, Term)>,
    /// As [`QueryOptions::substitute_in_sub_selects`], for [`Engine::update_all`]'s values too.
    pub substitute_in_sub_selects: bool,
}

/// Refuses an update with a `LOAD`: the request's fault, told before anything is written
/// (#2067). With `SILENT` it goes on, as SPARQL has it.
fn refuse_load(update: &spargebra::Update) -> Result<(), Error> {
    if update.operations.iter().any(|o| {
        matches!(
            o,
            spargebra::GraphUpdateOperation::Load { silent: false, .. }
        )
    }) {
        return Err(Error::Request(
            "LOAD is not supported: nothing is fetched from an address. Fetch the file and \
             send it to the Graph Store (POST /{dataset}/data?graph=IRI), or use the Import \
             page or tripletrail load"
                .into(),
        ));
    }
    Ok(())
}

/// Why a caller with access to only some graphs may not call a user-defined function whose
/// body reads the store.
const FUNCTIONS_REFUSED: &str = "User-defined functions that read the data are not available \
     with access to only some graphs or rows (functions whose body is one expression are)";

/// Refuses an update that may change a graph outside `writable`, or whose `WHERE` calls a
/// `SERVICE` other than [`SCOPED_SERVICES`], and narrows the dataset of its `WHERE` to
/// `readable`. Gives the dataset the scoped services read (#203): that of the `WHERE`s that
/// call one, which must all have the same.
fn limit_update(
    update: &mut spargebra::Update,
    readable: Option<&ReadableGraphs>,
    writable: Option<&ReadableGraphs>,
    deletable: Option<&ReadableGraphs>,
) -> Result<Option<QueryDataset>, Error> {
    use spargebra::GraphUpdateOperation as Op;
    use spargebra::algebra::GraphTarget;
    use spargebra::term::{GraphName as G, GraphNamePattern as P};
    let refused = |what: String| {
        Error::Forbidden(format!(
            "The update may change {what}, which you may not write"
        ))
    };
    let named = |n: &NamedNode| writable.is_none_or(|w| w.contains(n.as_ref().into()));
    let default = || writable.is_none_or(|w| w.default_graph);
    let graph = |g: &G| -> Result<(), Error> {
        match g {
            G::NamedNode(n) if !named(n) => Err(refused(format!("the graph {n}"))),
            G::DefaultGraph if !default() => Err(refused("the default graph".to_owned())),
            _ => Ok(()),
        }
    };
    let pattern = |g: &P| -> Result<(), Error> {
        match g {
            P::NamedNode(n) if !named(n) => Err(refused(format!("the graph {n}"))),
            P::DefaultGraph if !default() => Err(refused("the default graph".to_owned())),
            P::Variable(v) if writable.is_some() => {
                Err(refused(format!("the graphs of ?{}", v.as_str())))
            }
            _ => Ok(()),
        }
    };
    let target = |t: &GraphTarget| -> Result<(), Error> {
        match t {
            GraphTarget::NamedNode(n) if !named(n) => Err(refused(format!("the graph {n}"))),
            GraphTarget::DefaultGraph if !default() => Err(refused("the default graph".to_owned())),
            GraphTarget::NamedGraphs | GraphTarget::AllGraphs if writable.is_some() => {
                Err(refused("every graph".to_owned()))
            }
            _ => Ok(()),
        }
    };
    // What may lose triples (#1520): a graph to which the caller may only add does not.
    let removing = |what: String| {
        Error::Forbidden(format!(
            "The update may remove triples from {what}, to which you may only add (use \
             INSERT DATA or INSERT … WHERE, without DELETE, CLEAR, DROP, COPY or MOVE)"
        ))
    };
    let named_out = |n: &NamedNode| deletable.is_some_and(|d| !d.contains(n.as_ref().into()));
    let default_out = || deletable.is_some_and(|d| !d.default_graph);
    let removed = |g: &G| -> Result<(), Error> {
        match g {
            G::NamedNode(n) if named_out(n) => Err(removing(format!("the graph {n}"))),
            G::DefaultGraph if default_out() => Err(removing("the default graph".to_owned())),
            _ => Ok(()),
        }
    };
    let removed_pattern = |g: &P| -> Result<(), Error> {
        match g {
            P::NamedNode(n) if named_out(n) => Err(removing(format!("the graph {n}"))),
            P::DefaultGraph if default_out() => Err(removing("the default graph".to_owned())),
            P::Variable(v) if deletable.is_some() => {
                Err(removing(format!("the graphs of ?{}", v.as_str())))
            }
            _ => Ok(()),
        }
    };
    let cleared = |t: &GraphTarget| -> Result<(), Error> {
        match t {
            GraphTarget::NamedNode(n) if named_out(n) => Err(removing(format!("the graph {n}"))),
            GraphTarget::DefaultGraph if default_out() => {
                Err(removing("the default graph".to_owned()))
            }
            GraphTarget::NamedGraphs | GraphTarget::AllGraphs if deletable.is_some() => {
                Err(removing("every graph".to_owned()))
            }
            _ => Ok(()),
        }
    };
    // Checked as a whole first: one operation that removes refuses the update.
    for operation in &update.operations {
        match operation {
            Op::DeleteData { data } => data.iter().try_for_each(|q| removed(&q.graph_name))?,
            Op::DeleteInsert { delete, .. } => delete
                .iter()
                .try_for_each(|q| removed_pattern(&q.graph_name))?,
            Op::Clear { graph: t, .. } | Op::Drop { graph: t, .. } => cleared(t)?,
            Op::InsertData { .. } | Op::Load { .. } | Op::Create { .. } => {}
        }
    }
    let mut services = None;
    for operation in &mut update.operations {
        match operation {
            Op::InsertData { data } => data.iter().try_for_each(|q| graph(&q.graph_name))?,
            Op::DeleteData { data } => data.iter().try_for_each(|q| graph(&q.graph_name))?,
            Op::DeleteInsert {
                delete,
                insert,
                using,
                pattern: where_,
            } => {
                delete.iter().try_for_each(|q| pattern(&q.graph_name))?;
                insert.iter().try_for_each(|q| pattern(&q.graph_name))?;
                if let Some(r) = readable {
                    let text = where_.to_string();
                    let calls_service = text.contains("SERVICE ");
                    if calls_service {
                        scoped_services_only(where_, &text, blocked::Limit::Graphs)?;
                    }
                    let keep = |n: &NamedNode| r.contains(n.as_ref().into());
                    *using = Some(match using.take() {
                        Some(d) => spargebra::algebra::QueryDataset {
                            default: d.default.into_iter().filter(keep).collect(),
                            named: Some(match d.named {
                                Some(n) => n.into_iter().filter(keep).collect(),
                                None => r.named.clone(),
                            }),
                        },
                        None => spargebra::algebra::QueryDataset {
                            default: r.named.clone(),
                            named: Some(r.named.clone()),
                        },
                    });
                    if calls_service && let Some(d) = using {
                        let mut dataset = QueryDataset::new();
                        dataset.set_default_graph(
                            d.default.iter().cloned().map(GraphName::from).collect(),
                        );
                        dataset.set_available_named_graphs(
                            d.named
                                .iter()
                                .flatten()
                                .cloned()
                                .map(NamedOrBlankNode::from)
                                .collect(),
                        );
                        match &services {
                            Some(other) if *other != dataset => {
                                return Err(Error::Request(
                                    "With access to only some graphs, the operations of an \
                                     update that call a SERVICE must read the same graphs"
                                        .to_owned(),
                                ));
                            }
                            _ => services = Some(dataset),
                        }
                    }
                }
            }
            Op::Load { destination, .. } => graph(destination)?,
            Op::Clear { graph: t, .. } | Op::Drop { graph: t, .. } => target(t)?,
            Op::Create { graph: n, .. } => {
                if !named(n) {
                    return Err(refused(format!("the graph {n}")));
                }
            }
        }
    }
    Ok(services)
}

/// The dataset (`USING`, `WITH`) of each `DELETE`/`INSERT` operation whose `WHERE` calls a
/// `SERVICE`.
fn service_datasets(update: &spargebra::Update) -> Vec<Option<spargebra::algebra::QueryDataset>> {
    update
        .operations
        .iter()
        .filter_map(|operation| match operation {
            spargebra::GraphUpdateOperation::DeleteInsert { using, pattern, .. }
                if pattern.to_string().contains("SERVICE ") =>
            {
                Some(using.clone())
            }
            _ => None,
        })
        .collect()
}

/// The view of `snapshot` that the id rewrites read the union default graph from, with the
/// graphs they read: every graph, without the copies of a triple held by several (#808).
/// `None` when the query has nothing those rewrites take (groups, `MINUS`, `FILTER`, `ORDER
/// BY`), so a lookup never waits for the copies, or when they are not known: they are found
/// by a scan of the whole store only for a query whose triple patterns match at least an
/// eighth as many quads, the work that scan stands to save, and kept up to date after writes.
fn union_ids(
    query: &spargebra::Query,
    snapshot: tripletrail_store::Snapshot,
    cancelled: &dyn Fn() -> bool,
) -> Option<(tripletrail_store::Snapshot, GraphSelector)> {
    let scan = union_scan(query, &snapshot)?;
    let copies = snapshot.union_copies(scan, cancelled)?;
    Some((snapshot.with_rows(copies), GraphSelector::All))
}

/// Whether the id rewrites take a part of `query` (`None` if not), and if so whether its
/// triple patterns match enough of the store that finding the copies of triples in several
/// graphs is one scan of all quads rather than a look at the subjects written since.
fn union_scan(query: &spargebra::Query, snapshot: &tripletrail_store::Snapshot) -> Option<bool> {
    use spargebra::algebra::GraphPattern as P;
    let pattern = match query {
        spargebra::Query::Select { pattern, .. }
        | spargebra::Query::Ask { pattern, .. }
        | spargebra::Query::Construct { pattern, .. } => pattern,
        spargebra::Query::Describe { .. } => return None,
    };
    // Whether a part the rewrites take is there, and the quads the triple patterns match.
    fn walk(p: &P, snapshot: &tripletrail_store::Snapshot, taken: &mut bool, matches: &mut usize) {
        let id = |t: &spargebra::term::TermPattern| match t {
            spargebra::term::TermPattern::NamedNode(n) => Some(snapshot.term_id(n.into())),
            spargebra::term::TermPattern::Literal(l) => Some(snapshot.term_id(l.into())),
            _ => None,
        };
        match p {
            P::Bgp { patterns } => {
                for t in patterns {
                    let (s, o) = (id(&t.subject), id(&t.object));
                    let pr = match &t.predicate {
                        spargebra::term::NamedNodePattern::NamedNode(n) => {
                            Some(snapshot.term_id(n.into()))
                        }
                        _ => None,
                    };
                    // A term the store doesn't hold matches nothing.
                    if [s, pr, o].contains(&Some(None)) {
                        continue;
                    }
                    *matches = matches.saturating_add(snapshot.estimate_ids(
                        s.flatten(),
                        pr.flatten(),
                        o.flatten(),
                        GraphSelector::All,
                    ));
                }
            }
            P::Path { .. } | P::Values { .. } | P::Service { .. } => {}
            P::Group { inner, .. } | P::OrderBy { inner, .. } => {
                *taken = true;
                walk(inner, snapshot, taken, matches);
            }
            P::Minus { left, right } => {
                *taken = true;
                walk(left, snapshot, taken, matches);
                walk(right, snapshot, taken, matches);
            }
            P::Filter { inner, .. } => {
                *taken = true;
                walk(inner, snapshot, taken, matches);
            }
            P::Join { left, right }
            | P::LeftJoin { left, right, .. }
            | P::Lateral { left, right }
            | P::Union { left, right } => {
                walk(left, snapshot, taken, matches);
                walk(right, snapshot, taken, matches);
            }
            P::Graph { inner, .. }
            | P::Extend { inner, .. }
            | P::Distinct { inner }
            | P::Reduced { inner }
            | P::Slice { inner, .. }
            | P::Project { inner, .. } => walk(inner, snapshot, taken, matches),
        }
    }
    let (mut taken, mut matches) = (false, 0);
    walk(pattern, snapshot, &mut taken, &mut matches);
    if !taken {
        return None;
    }
    Some(matches >= snapshot.len() / 8)
}

/// The query's own dataset (`FROM`, `FROM NAMED`), taken out of it.
fn take_dataset(query: &mut spargebra::Query) -> Option<spargebra::algebra::QueryDataset> {
    match query {
        spargebra::Query::Select { dataset, .. }
        | spargebra::Query::Construct { dataset, .. }
        | spargebra::Query::Describe { dataset, .. }
        | spargebra::Query::Ask { dataset, .. } => dataset.take(),
    }
}

/// Puts back the dataset [`take_dataset`] took.
fn set_dataset(query: &mut spargebra::Query, own: Option<spargebra::algebra::QueryDataset>) {
    match query {
        spargebra::Query::Select { dataset, .. }
        | spargebra::Query::Construct { dataset, .. }
        | spargebra::Query::Describe { dataset, .. }
        | spargebra::Query::Ask { dataset, .. } => *dataset = own,
    }
}

/// The union of all graphs as a query's default graph.
fn union_dataset() -> QueryDataset {
    let mut d = QueryDataset::new();
    d.set_default_graph_as_union();
    d
}

/// `COPY`, `MOVE` and `ADD DEFAULT TO <g>` read the right default graph, as it was before the
/// request (#782). spargebra writes `COPY DEFAULT TO <g>` as `DROP SILENT GRAPH <g>` and then
/// an `INSERT` into `<g>` of every triple, with variables of its own
/// ([`spargebra::COPY_VARIABLES`]; `MOVE` adds a `DROP DEFAULT`, `ADD` has no drop).
/// - On a store that reads the union of all graphs as its default graph, that `INSERT` reads
///   the stored default graph, as Fuseki's does under `tdb2:unionDefaultGraph` (Jena takes
///   the dataset's own default graph for these operations): it gets
///   `USING <urn:x-arq:DefaultGraph>`.
/// - Where the default graph of the `INSERT` is a union that includes `<g>` (a caller that
///   reads only some graphs, `USING <g>`), the drop would empty part of the source before it
///   is read; since `<g>` ends up holding the source, which includes all of `<g>`, the drop
///   is left out.
fn copy_reads_before_drop(update: &mut spargebra::Update, union_default: bool) {
    use spargebra::GraphUpdateOperation as Op;
    use spargebra::algebra::{GraphPattern, GraphTarget, QueryDataset};
    use spargebra::term::{GraphNamePattern, NamedNodePattern, TermPattern, TriplePattern};
    // Only the operations spargebra writes for COPY, MOVE and ADD: not an update a user wrote
    // the same way, which keeps reading the union.
    let spo = spargebra::COPY_VARIABLES.map(Variable::new_unchecked);
    let all = GraphPattern::Bgp {
        patterns: vec![TriplePattern {
            subject: spo[0].clone().into(),
            predicate: spo[1].clone().into(),
            object: spo[2].clone().into(),
        }],
    };
    let mut drops = Vec::new();
    for i in 0..update.operations.len() {
        let Op::DeleteInsert {
            delete,
            insert,
            using,
            pattern,
        } = &mut update.operations[i]
        else {
            continue;
        };
        // The INSERT that spargebra writes for a copy of the default graph.
        let [quad] = insert.as_slice() else {
            continue;
        };
        let GraphNamePattern::NamedNode(to) = &quad.graph_name else {
            continue;
        };
        let copies = delete.is_empty()
            && **pattern == all
            && matches!(&quad.subject, TermPattern::Variable(v) if *v == spo[0])
            && matches!(&quad.predicate, NamedNodePattern::Variable(v) if *v == spo[1])
            && matches!(&quad.object, TermPattern::Variable(v) if *v == spo[2]);
        if !copies {
            continue;
        }
        match using {
            None if union_default => {
                *using = Some(QueryDataset {
                    default: vec![NamedNode::new_unchecked(
                        tripletrail_store::STORED_DEFAULT_GRAPH,
                    )],
                    named: None,
                });
            }
            Some(dataset) if dataset.default.contains(to) && i > 0 => {
                let to = to.clone();
                if matches!(
                    &update.operations[i - 1],
                    Op::Drop { silent: true, graph: GraphTarget::NamedNode(n) } if *n == to
                ) {
                    drops.push(i - 1);
                }
            }
            _ => {}
        }
    }
    for i in drops.into_iter().rev() {
        update.operations.remove(i);
    }
}

impl Error {
    /// Whether the query made no call to a remote endpoint because the server already makes as
    /// many as it may ([`remote::RemoteConfig::calls`]). A server answers 503.
    pub fn is_refused_service(&self) -> bool {
        let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(self);
        while let Some(e) = cause {
            if e.is::<spareval::ServiceRefused>() {
                return true;
            }
            cause = e.source();
        }
        false
    }

    /// Whether the error is the request's fault: a wrong parameter of one of the engine's own
    /// services (`path`, `pgr`, `window`, `st`), or a SERVICE no handler answers, anywhere in
    /// the chain of causes. A server answers it as a bad request.
    pub fn is_bad_service_request(&self) -> bool {
        let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(self);
        while let Some(e) = cause {
            if matches!(e.downcast_ref(), Some(path::PathError::Request(_)))
                || matches!(e.downcast_ref(), Some(window::WindowError::Request(_)))
                || matches!(e.downcast_ref(), Some(StError::Request(_)))
                || matches!(e.downcast_ref(), Some(tripletrail_pgr::PgrError::Request(_)))
                // A SERVICE in a service's own query (a stored tt:edgeQuery, #861), where
                // no handler answers it.
                || matches!(
                    e.downcast_ref(),
                    Some(oxigraph::sparql::QueryEvaluationError::UnsupportedService(_))
                )
            {
                return true;
            }
            cause = e.source();
        }
        false
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A request the engine refuses before running it, such as protocol options that
    /// conflict with the update.
    #[error("{0}")]
    Request(String),
    /// A request that would read or write graphs outside the caller's access (#201).
    #[error("{0}")]
    Forbidden(String),
    #[error(transparent)]
    Syntax(#[from] oxigraph::sparql::SparqlSyntaxError),
    #[error(transparent)]
    Query(#[from] oxigraph::sparql::QueryEvaluationError),
    #[error(transparent)]
    Update(#[from] oxigraph::sparql::UpdateEvaluationError),
    #[error(transparent)]
    Storage(#[from] oxigraph::store::StorageError),
    #[error(transparent)]
    Loader(#[from] oxigraph::store::LoaderError),
    #[error(transparent)]
    Dataset(#[from] DatasetError),
    #[error("network directory: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Shacl(#[from] validate::ShaclError),
    /// A search that could not wait for the full-text index, which is still being built.
    #[error("the full-text index is still being built: try again soon")]
    IndexBuilding,
    /// A GeoParquet file that cannot be read or written (feature `geoparquet`).
    #[error("GeoParquet: {0}")]
    GeoParquet(String),
}

/// The most bytes of terms that the rows of one side of a spatial join are read into.
const MAX_ROWS_BYTES: usize = 256 << 20;

/// The `st:` names that are an aggregate with one argument, as in PostGIS, and a function of two
/// geometries otherwise, each with the name that is always the aggregate.
pub(crate) const BOTH: [(&str, &str); 3] = [
    ("ST_MakeLine", "ST_MakeLineAgg"),
    ("ST_Union", "ST_UnionAgg"),
    ("ST_Collect", "ST_CollectAgg"),
];

/// The IRI of a name of [`BOTH`].
fn st_name(name: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{}{name}", tripletrail_geo::ST))
}

/// The custom functions [`Engine::evaluator`] registers, by IRI: every function of
/// [`tripletrail_geo::function_table`]. The SPARQL Service Description lists these, so a new
/// function shows up there without anyone having to add it.
pub fn extension_functions() -> Vec<NamedNode> {
    tripletrail_geo::function_table()
        .into_iter()
        .map(|(name, _)| name)
        .chain(
            tripletrail_fx::functions()
                .into_iter()
                .map(|(name, _)| name),
        )
        .chain(xfn::functions().into_iter().map(|(name, _)| name))
        .chain(xfn::builtin_aliases())
        .chain(
            ttfn::functions()
                .into_iter()
                .map(|(name, _)| name)
                .filter(|n| {
                    !n.as_str().ends_with("#skolemKey")
                        && !n.as_str().ends_with("#iriString")
                        && !n.as_str().ends_with("#uriString")
                        && !n.as_str().ends_with("#splitParts")
                        && !n.as_str().ends_with("#splitPart")
                }),
        )
        .chain(ttfn::rewritten())
        .chain(temporal::names())
        .collect()
}

/// The custom aggregates [`Engine::evaluator`] registers, by IRI: the aggregates of
/// [`tripletrail_geo::aggregate_functions`], and those of [`BOTH`] with one argument.
pub fn extension_aggregates() -> Vec<NamedNode> {
    let mut names: Vec<NamedNode> = tripletrail_geo::aggregate_functions()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    names.extend(BOTH.iter().map(|(name, _)| st_name(name)));
    names.extend(statagg::aggregates().into_iter().map(|(name, _)| name));
    names
}

/// The SERVICE handlers [`Engine::evaluator`] registers, by IRI (pgRouting, the
/// set-returning `ST_*` functions, window functions and path search).
pub fn extension_services() -> Vec<NamedNode> {
    [PGR_SERVICE, ST_SERVICE, WINDOW_SERVICE, PATH_SERVICE]
        .into_iter()
        .map(NamedNode::new_unchecked)
        .collect()
}

/// Runs Facade-X SERVICE patterns on a tripletrail store of their own: bulk loading the
/// generated triples there is several times faster than into an in-memory Oxigraph dataset,
/// and the pattern gets the engine's planner.
struct FxBackend;

impl tripletrail_fx::Backend for FxBackend {
    fn evaluate(
        &self,
        quads: Vec<oxigraph::model::Quad>,
        query: spargebra::Query,
        fx: &FxService,
    ) -> Result<QuerySolutionIter<'static>, tripletrail_fx::FxError> {
        let backend = |e: Error| tripletrail_fx::FxError::Backend(Box::new(e));
        let store = tripletrail_store::Store::new();
        store
            .bulk_load_quads(quads)
            .map_err(|e| backend(DatasetError::from(e).into()))?;
        let engine = Self::engine(store, fx);
        match engine.query(&query.to_string()).map_err(backend)? {
            QueryResults::Solutions(solutions) => Ok(solutions),
            _ => unreachable!("a SELECT gives solutions"),
        }
    }
}

impl FxBackend {
    fn engine(store: tripletrail_store::Store, fx: &FxService) -> Engine {
        Engine {
            fx: Some(fx.clone()),
            ..Engine::from_store(store)
        }
    }
}

/// An evaluator with the geo functions, made once (#186): the routing and `st:` SERVICEs
/// make one for each call.
fn geo_evaluator() -> SparqlEvaluator {
    static GEO: OnceLock<SparqlEvaluator> = OnceLock::new();
    GEO.get_or_init(|| tripletrail_geo::register(SparqlEvaluator::new()))
        .clone()
}

/// The default of [`Engine::set_default_executor_ids`], for the whole process.
static EXECUTOR_IDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

thread_local! {
    /// The snapshot [`Engine::query_on`] has queries of its store read, on this thread.
    static PINNED: std::cell::RefCell<Option<Snapshot>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` with the queries of the snapshot's store on this thread reading `snapshot`.
fn with_pinned<R>(snapshot: Snapshot, f: impl FnOnce() -> R) -> R {
    struct Unpin(Option<Snapshot>);
    impl Drop for Unpin {
        fn drop(&mut self) {
            PINNED.with(|p| *p.borrow_mut() = self.0.take());
        }
    }
    let _unpin = Unpin(PINNED.with(|p| p.borrow_mut().replace(snapshot)));
    f()
}

/// The snapshot of `store` that its queries on this thread read, if not a new one.
fn pinned_snapshot(store: &Dataset) -> Option<Snapshot> {
    match store {
        Dataset::TripleTrail(store) => pinned(store),
        Dataset::Oxigraph(_) => None,
    }
}

fn pinned(store: &tripletrail_store::Store) -> Option<Snapshot> {
    PINNED
        .with(|p| p.borrow().clone())
        .filter(|s| s.store_id() == store.store_id())
}

/// The snapshot a query of `store` reads: a new one, or the one [`Engine::query_on`] gives.
fn query_snapshot(store: &tripletrail_store::Store) -> Snapshot {
    pinned(store).unwrap_or_else(|| store.snapshot())
}

/// Whether the id executor runs this query: its `#pragma tt.executor`, else the default.
pub(crate) fn executor_ids() -> bool {
    Hints::current()
        .executor_ids
        .unwrap_or_else(|| EXECUTOR_IDS.load(Ordering::Relaxed))
}

/// A store plus the evaluator extensions. Cheap to clone.
#[derive(Clone)]
pub struct Engine {
    /// Waits for a running spatial index save when the last clone goes (#707). First, so it
    /// is dropped before the store: the save is finished before the store's lock is released.
    _saves: Arc<SavesWait>,
    store: Dataset,
    networks: Arc<NetworkCache>,
    pgr: PgrService,
    st: StService,
    window: WindowService,
    spatial: Arc<SpatialState>,
    results: Arc<cache::ResultCache>,
    statistics: Arc<statistics::Cache>,
    profile: Arc<profile::Cache>,
    cancellation: Option<CancellationToken>,
    /// `SERVICE <x-sparql-anything:…>` calls, off unless [`Engine::with_fx`] enabled them.
    fx: Option<FxService>,
    /// Named virtual graphs: `GRAPH <iri>` read as `SERVICE <x-sparql-anything:…>` (#216).
    fx_graphs: Arc<std::collections::HashMap<NamedNode, NamedNode>>,
    /// `SERVICE <https://…>` calls to remote endpoints, off unless
    /// [`Engine::with_remote_services`] allowed some.
    #[cfg(feature = "remote-service")]
    remote: Option<remote::RemoteService>,
    /// The evaluator with every function registered, made once for this store: registering
    /// them (about a thousand geo functions) for each query took 0.3 ms, most of a small
    /// query's time (#186). Each query clones it and adds its services.
    functions: Arc<OnceLock<SparqlEvaluator>>,
    /// The full-text index of `tt:search` (#188), built on the first search after a change.
    text: text_build::Kept,
    /// The properties the full-text indexes cover: [`text::INDEXED`] and the dataset's own.
    text_properties: Arc<Mutex<Arc<[NamedNode]>>>,
    /// Full-text indexes of what callers limited to some graphs or rows see (#203), by
    /// [`Engine::text_view`]'s key, the latest last.
    text_views: Arc<Mutex<Vec<TextView>>>,
    /// The view indexes built and patched so far, for tests ([`Engine::text_view_work`]).
    text_view_work: Arc<[std::sync::atomic::AtomicUsize; 2]>,
    /// The vector indexes of `tt:nearest` (#236), by view (0 for the whole store) and
    /// property, the latest used last.
    vectors: Arc<Mutex<Vec<VectorSlot>>>,
    /// How many vectors of one length an index needs before it makes a graph of them
    /// ([`Engine::set_vector_graph_min`]).
    vector_graph_min: Arc<std::sync::atomic::AtomicUsize>,
    /// The offset, in minutes east of UTC, that the temporal functions read values without a
    /// timezone at ([`Engine::set_time_offset`]; UTC by default).
    time_offset: Arc<std::sync::atomic::AtomicI64>,
    /// Where the validity of entities is declared (#302): the source
    /// ([`Engine::set_validity_source`]) and the declarations last read from it.
    validity: Arc<validity::State>,
    /// How many queries ordered by `tt:cosine` the vector index answered.
    cosine_orders: Arc<AtomicU64>,
    /// How many parts of queries by callers limited to some graphs or rows the count and
    /// id-row shortcuts answered (#204).
    view_shortcuts: Arc<AtomicU64>,
    /// The filters of the views [`Engine::view_shortcuts`] read, by [`ViewKey`] and the row
    /// rules' filter (the same one, not only one with the same fingerprint), the latest used
    /// last: finding the copies within some graphs and merging them with row rules is
    /// done once per store version, not for each query.
    view_filters: Arc<Mutex<Vec<(ViewKey, ViewFilter, ViewFilter)>>>,
    /// User-defined functions (`sh:SPARQLFunction`, #235).
    udf: Arc<udf::Functions>,
    /// `geof:` tests and distances refuse geometries in different CRSs ([`Engine::with_strict_crs`]).
    strict_crs: bool,
    /// The dataset the built-in services read: that of the query that calls them (`FROM`,
    /// `USING`, the protocol's; #2033), narrowed for a caller who reads only some graphs (#203).
    service_dataset: Option<QueryDataset>,
    /// Whether `service_dataset` is a caller's limit: what reads the store past it is refused.
    service_limited: bool,
    /// What the built-in services read for a caller under row rules (#202): the rows the
    /// calling query sees, so their sub-selects and searches see no more.
    service_rows: Option<tripletrail_store::RowView>,
    /// What checks the writes of the store ([`Engine::check_writes`]).
    write_check: Arc<Mutex<Option<Arc<write_check::Checker>>>>,
}

/// What [`Engine::view_shortcuts`] makes of a query: the query rewritten for the evaluator,
/// or its whole answer from the id executor. Made once a query: its size does not matter.
#[allow(clippy::large_enum_variant)]
enum Viewed {
    Query(spargebra::Query),
    Answer(QueryResults<'static>),
}

/// What a view of [`Engine::view_shortcuts`] shows: the store version, the graphs (`None` for
/// all of them) and the fingerprint of the rows row rules hide (0 for none).
type ViewKey = (u64, Option<Vec<u64>>, u64);

/// The filter of such a view; `None` when it hides nothing.
type ViewFilter = Option<Arc<tripletrail_store::RowFilter>>;

/// How many view filters [`Engine::view_shortcuts`] keeps.
const VIEW_FILTERS: usize = 8;

/// The full-text index of what some callers see (#203), by [`Engine::text_view`]'s key: a
/// slot of its own, so the searches of one view wait for its one build or patch.
type TextView = (u64, Arc<Mutex<Option<Arc<text::TextIndex>>>>);

/// The key of what `source` shows: its graphs and the rows it hides.
fn view_key(source: &text::Source) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source
        .graphs
        .as_ref()
        .map(|g| g.iter().map(|t| t.0).collect::<Vec<_>>())
        .hash(&mut hasher);
    source
        .snapshot
        .rows()
        .map(|r| r.fingerprint())
        .hash(&mut hasher);
    hasher.finish()
}

/// The vector index of one property in what some callers see (#236): a slot of its own, as
/// for [`TextView`].
type VectorSlot = (u64, NamedNode, Arc<Mutex<Option<Arc<vector::VectorIndex>>>>);

/// Roughly the heap bytes an engine holds for its dataset, by part (see
/// [`Engine::memory_use`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryUse {
    pub dictionary: usize,
    pub quads: usize,
    /// The geometry literals parsed so far.
    pub geometries: usize,
    /// The spatial index and its views for callers who see some graphs only.
    pub spatial_index: usize,
    /// The full-text index and its views.
    pub text_index: usize,
    /// The vector indexes of `tt:nearest` (#236).
    pub vector_indexes: usize,
    /// The value-ordered indexes of numeric objects, for range FILTERs.
    pub range_indexes: usize,
    pub result_cache: usize,
    pub routing_networks: usize,
    /// The copies of triples in several graphs, for the union default graph (#808).
    pub union_copies: usize,
    /// The order of the store's IRIs and strings, which `MIN`, `MAX` and `ORDER BY` read
    /// (#392).
    pub string_ranks: usize,
}

impl MemoryUse {
    pub fn total(&self) -> usize {
        self.dictionary
            + self.quads
            + self.geometries
            + self.spatial_index
            + self.text_index
            + self.vector_indexes
            + self.range_indexes
            + self.result_cache
            + self.routing_networks
            + self.union_copies
            + self.string_ranks
    }

    /// The parts by name, as `/$/stats` and `/$/metrics` show them.
    pub fn parts(&self) -> [(&'static str, usize); 11] {
        [
            ("dictionary", self.dictionary),
            ("quads", self.quads),
            ("geometries", self.geometries),
            ("spatialIndex", self.spatial_index),
            ("textIndex", self.text_index),
            ("vectorIndexes", self.vector_indexes),
            ("rangeIndexes", self.range_indexes),
            ("resultCache", self.result_cache),
            ("routingNetworks", self.routing_networks),
            ("unionCopies", self.union_copies),
            ("stringRanks", self.string_ranks),
        ]
    }
}

/// A view of the spatial index: key, store generation, index generation, the view.
type IndexView = (u64, u64, u64, Arc<SpatialIndex>);

#[derive(Default)]
struct SpatialState {
    enabled: AtomicBool,
    /// Whether the rewrite gets cardinality estimates (the cost model).
    costed: AtomicBool,
    /// Whether the cost model may answer a join of two large sides with the sweep-line join.
    sweep: AtomicBool,
    /// Changed with [`SpatialState::keep`] only.
    index: Mutex<Option<Arc<SpatialIndex>>>,
    /// The writes since the build of an index began, while one is being built (#2434). Changed
    /// under the lock of `index`.
    queue: Mutex<Option<index_writes::Queue>>,
    /// Whether `index` holds one, to ask without its lock: a write holds that while it patches
    /// the index (#1999).
    built: AtomicBool,
    /// Held while the index is built, so queries that need it wait for one build instead
    /// of each starting their own. Writes never take it.
    build: Mutex<()>,
    /// Advanced by every write that changes the index (or drops it): a build that saw it
    /// change while it read the store is out of date.
    generation: AtomicU64,
    /// The [`Store::generation`](tripletrail_store::Store::generation) whose quads the index
    /// holds, kept up to date by each write's refresh and set to `u64::MAX` when that is not
    /// known (a refresh came out of order, or without the commit's generation): a checkpoint
    /// saves the index only when it is the store's (#491). Changed under the index lock.
    indexed_at: AtomicU64,
    /// The index's saves beside the checkpoints, made on a thread of their own (#491).
    saves: Mutex<Saves>,
    /// Signalled when the saves are done (see [`Engine::wait_for_saved_index`]).
    saved: std::sync::Condvar,
    /// The predicates whose geometry literals the index holds.
    predicates: Mutex<IndexedPredicates>,
    /// Whether the index is rebuilt in the background as soon as a write drops it
    /// (see [`Engine::warm_up`]).
    warm: AtomicBool,
    /// Whether a background build is under way or about to start.
    building: AtomicBool,
    /// Whether a background build waits to try again (one per engine, #1082).
    retrying: AtomicBool,
    /// Advanced when a memory quota evicts the index, which is then not built again until a
    /// query needs it: a background build that waits to try again gives up (#1082).
    evictions: AtomicU64,
    /// Builds that fail on purpose, for tests of the background build's retries (#1082).
    #[cfg(test)]
    failing_builds: std::sync::atomic::AtomicUsize,
    /// Called after each build has read the store, before its index is kept (#2434).
    #[cfg(test)]
    during_build: Mutex<Option<DuringBuild>>,
    last: Mutex<RewriteStats>,
    counts: Mutex<Counts>,
    /// Value-ordered numeric objects per predicate, for range FILTERs (see `range`).
    ranges: range::RangeIndexes,
    /// How many objects of a predicate are not geometry literals, by predicate (for the
    /// nearest-neighbour path), with a count of the writes that may change them: a count
    /// taken while a write went by is not kept.
    non_geometry: Mutex<HashMap<String, usize>>,
    writes: AtomicU64,
    /// The spatial index as callers with access to some graphs only see it (#203): by
    /// [`ReadableGraphs::fingerprint`] and the store generation it was made at, newest last.
    /// Views of the index (#203, #202): key, store generation, and the index's own
    /// generation they were made from (the index is patched after a write commits).
    views: Mutex<Vec<IndexView>>,
    /// Whether queries and updates read the union of all graphs as their default graph (see
    /// [`Engine::set_union_default_graph`]).
    union_default_graph: AtomicBool,
    /// Compiled row rules (#202), see [`Engine::compile_row_rules_cached`].
    row_filters: Mutex<row_rules::Cache>,
}

#[cfg(test)]
type DuringBuild = Box<dyn Fn(&Engine) + Send + Sync>;

impl SpatialState {
    /// Puts `new` in place of the index whose lock is `index`.
    fn keep(&self, index: &mut Option<Arc<SpatialIndex>>, new: Option<Arc<SpatialIndex>>) {
        self.built.store(new.is_some(), Ordering::SeqCst);
        *index = new;
    }

    /// Tells the build of an index, if one is under way, of a write. Under the lock of `index`.
    fn queued(&self, tell: impl FnOnce(&mut index_writes::Queue)) {
        if let Some(queue) = &mut *self.queue.lock_unpoisoned() {
            tell(queue);
        }
    }
}

/// The spatial index's saves beside the checkpoints (#491).
#[derive(Default)]
struct Saves {
    /// The next one to make, replacing one not yet started.
    pending: Option<SaveJob>,
    /// Whether a thread is making them.
    busy: bool,
    /// The index files last saved or opened, with the index's generation
    /// (`SpatialState::generation`) then: a checkpoint whose index still has it names those
    /// files instead of writing any, and one whose index changed writes a delta against them
    /// when it can (#702).
    last: Option<(SavedIndex, u64)>,
}

struct SaveJob {
    /// The store, held until the index is saved, so its directory stays locked while the
    /// file is written (#707): a second open never sees a save half done.
    _store: tripletrail_store::Store,
    index: Arc<SpatialIndex>,
    /// `SpatialState::generation` when the index was taken.
    generation: u64,
    dir: std::path::PathBuf,
    key: [u64; 2],
}

/// Saves `job`'s index in its checkpoint directory on a thread of its own, after the saves
/// asked for before it: the checkpoint that asks does not wait for the file (#491).
fn save_index(state: &Arc<SpatialState>, job: SaveJob) {
    let mut saves = state.saves.lock_unpoisoned();
    saves.pending = Some(job);
    if saves.busy {
        return;
    }
    saves.busy = true;
    drop(saves);
    let state = Arc::clone(state);
    let spawned = std::thread::Builder::new()
        .name("spatial-save".into())
        .spawn({
            let state = Arc::clone(&state);
            move || save_pending(&state)
        });
    if spawned.is_err() {
        save_pending(&state);
    }
}

/// Waits for the spatial index saves of an engine when its last clone is dropped (#707), at
/// most [`SAVE_WAIT`].
struct SavesWait(Arc<SpatialState>);

impl Drop for SavesWait {
    fn drop(&mut self) {
        wait_for_saves(&self.0, Some(SAVE_WAIT));
    }
}

/// How long a dropped engine waits for its spatial index save (#707). A save not done by
/// then goes on: it holds the store, so the directory stays locked until it ends, and a
/// process that exits meanwhile leaves a `.tmp` file, which the next open removes.
const SAVE_WAIT: Duration = Duration::from_secs(120);

/// How long a background build of the spatial index that was not kept waits before it tries
/// again, doubled each time up to [`INDEX_RETRY_MAX`] (#1082).
#[cfg(not(test))]
const INDEX_RETRY_FIRST: Duration = Duration::from_secs(1);
#[cfg(test)]
const INDEX_RETRY_FIRST: Duration = Duration::from_millis(10);
#[cfg(not(test))]
const INDEX_RETRY_MAX: Duration = Duration::from_secs(60);
#[cfg(test)]
const INDEX_RETRY_MAX: Duration = Duration::from_millis(100);

/// Waits until `state`'s index saves are written, at most `limit`; false if they are not.
/// A wait over a second is logged.
fn wait_for_saves(state: &SpatialState, limit: Option<Duration>) -> bool {
    let started = Instant::now();
    let mut saves = state.saves.lock_unpoisoned();
    while saves.busy {
        let waited = started.elapsed();
        if limit.is_some_and(|l| waited >= l) {
            tripletrail_geo::messages::warning(format_args!(
                "tripletrail: the spatial index save goes on after {:.1} s: not waited for",
                waited.as_secs_f64()
            ));
            return false;
        }
        let step = limit.map_or(Duration::from_secs(1), |l| {
            (l - waited).min(Duration::from_secs(1))
        });
        saves = match state.saved.wait_timeout(saves, step) {
            Ok((saves, _)) => saves,
            Err(e) => e.into_inner().0,
        };
    }
    drop(saves);
    let waited = started.elapsed();
    if waited >= Duration::from_secs(1) {
        tripletrail_geo::messages::info(format_args!(
            "tripletrail: waited {:.1} s for the spatial index save",
            waited.as_secs_f64()
        ));
    }
    true
}

/// Milliseconds each spatial index save waits before it writes, for tests of a slow save
/// (#707): [`slow_spatial_index_saves`], or `TRIPLETRAIL_TEST_SAVE_DELAY_MS` read once.
static SAVE_DELAY_MS: OnceLock<AtomicU64> = OnceLock::new();

fn save_delay() -> &'static AtomicU64 {
    SAVE_DELAY_MS.get_or_init(|| {
        AtomicU64::new(
            std::env::var("TRIPLETRAIL_TEST_SAVE_DELAY_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        )
    })
}

/// Makes every spatial index save in this process wait `ms` milliseconds before it writes:
/// a hook for tests of a slow save (#707).
#[doc(hidden)]
pub fn slow_spatial_index_saves(ms: u64) {
    save_delay().store(ms, Ordering::SeqCst);
}

fn save_pending(state: &SpatialState) {
    loop {
        let (job, last) = {
            let mut saves = state.saves.lock_unpoisoned();
            match saves.pending.take() {
                Some(job) => (job, saves.last.clone()),
                None => {
                    saves.busy = false;
                    state.saved.notify_all();
                    return;
                }
            }
        };
        let delay = save_delay().load(Ordering::SeqCst);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        let linked = match &last {
            Some((saved, g)) if *g == job.generation => {
                SpatialIndex::link_saved(&job.dir, saved, job.key).unwrap_or(false)
            }
            _ => false,
        };
        if linked {
            continue;
        }
        let saved = match job
            .index
            .save(&job.dir, job.key, last.as_ref().map(|(s, _)| s))
        {
            Ok(saved) => saved,
            Err(e) => {
                tripletrail_geo::messages::warning(format_args!(
                    "tripletrail: spatial index not saved with the checkpoint: {e}"
                ));
                None
            }
        };
        // A save that failed or was not possible leaves nothing to build a delta on.
        state.saves.lock_unpoisoned().last = saved.map(|s| (s, job.generation));
    }
}

/// On Oxigraph's store a triple-pattern estimate is a count of the matches, stopped here: the
/// cost model only needs to know that a pattern is large.
const COUNT_CAP: usize = 250_000;
/// Cached estimates kept at most; the cache starts over beyond.
const COUNTS_KEPT: usize = 4096;

/// Triple-pattern estimates (subject, predicate, object as constants or `None`, every graph
/// or the default one), kept until a write touches their predicate.
#[derive(Default)]
struct Counts {
    entries: HashMap<CountKey, usize>,
}

type CountKey = (Option<Term>, Option<NamedNode>, Option<Term>, bool);

impl Counts {
    /// Drops the estimates a write of quads with these predicates may have changed.
    fn invalidate(&mut self, predicates: &HashSet<&str>) {
        self.entries
            .retain(|(_, p, _, _), _| p.as_ref().is_some_and(|p| !predicates.contains(p.as_str())));
    }
}

impl Engine {
    /// A new in-memory engine, on the tripletrail store, or on Oxigraph's store when the
    /// environment variable `TRIPLETRAIL_STORE` is `oxigraph`.
    pub fn new() -> Result<Self, Error> {
        if std::env::var("TRIPLETRAIL_STORE").as_deref() == Ok("oxigraph") {
            return Self::new_oxigraph();
        }
        Ok(Self::new_tripletrail())
    }

    /// A new in-memory engine on Oxigraph's store.
    pub fn new_oxigraph() -> Result<Self, Error> {
        Ok(Self::from_store(Store::new()?))
    }

    /// A new in-memory engine on the tripletrail store.
    pub fn new_tripletrail() -> Self {
        Self::from_store(tripletrail_store::Store::new())
    }

    /// An engine on the tripletrail store kept in directory `dir` (created if needed). `dir`
    /// is the directory of one dataset: for a server's `--location`, `<location>/<name>`.
    pub fn open_tripletrail(dir: impl AsRef<std::path::Path>) -> Result<Self, Error> {
        let store = tripletrail_store::Store::open(dir).map_err(DatasetError::from)?;
        Ok(Self::from_store(store))
    }

    /// An engine on the tripletrail store in directory `dir`, opened for reading only: the
    /// checkpoint files are memory-mapped, nothing in `dir` changes, and updates and loads
    /// fail with [`tripletrail_store::StoreError::ReadOnly`]. For datasets that are published once
    /// and only queried, e.g. a directory written by [`Engine::save`]. `dir` is the directory of
    /// one dataset, as for [`Engine::open_tripletrail`]; any other is an error.
    pub fn open_read_only(dir: impl AsRef<std::path::Path>) -> Result<Self, Error> {
        let store = tripletrail_store::Store::open_read_only(dir).map_err(DatasetError::from)?;
        Ok(Self::from_store(store))
    }

    /// Writes the data, as it is now, to a new on-disk dataset directory `dir` that
    /// [`Engine::open_tripletrail`], [`Engine::open_read_only`] and `tripletrail serve --location`
    /// open without a load step: a checkpoint of the tripletrail store with the parsed geometries in
    /// binary form. It is written under a temporary name and renamed at the end, so `dir`
    /// never holds a half-written dataset; `dir` must not exist or be empty. On Oxigraph's
    /// store the quads are copied into an tripletrail store first.
    pub fn save(&self, dir: impl AsRef<std::path::Path>) -> Result<(), Error> {
        let dir = dir.as_ref();
        match &self.store {
            Dataset::TripleTrail(store) => store.save_to(dir).map_err(DatasetError::from)?,
            Dataset::Oxigraph(store) => {
                let copy = tripletrail_store::Store::new();
                let mut quads = store.iter();
                let mut error = None;
                let batches = std::iter::from_fn(|| {
                    let mut batch = Vec::with_capacity(1 << 16);
                    for q in quads.by_ref() {
                        match q {
                            Ok(q) => batch.push(q),
                            Err(e) => {
                                error = Some(e);
                                break;
                            }
                        }
                        if batch.len() == 1 << 16 {
                            break;
                        }
                    }
                    (!batch.is_empty()).then_some(batch)
                });
                copy.bulk_load_quad_batches(batches)
                    .map_err(DatasetError::from)?;
                if let Some(e) = error {
                    return Err(e.into());
                }
                copy.save_to(dir).map_err(DatasetError::from)?;
            }
        }
        Ok(())
    }

    /// Whether writes are refused (see [`Engine::open_read_only`]).
    pub fn is_read_only(&self) -> bool {
        matches!(&self.store, Dataset::TripleTrail(s) if s.is_read_only())
    }

    /// An engine on an existing store: Oxigraph's [`Store`] or an [`tripletrail_store::Store`].
    pub fn from_store(store: impl Into<Dataset>) -> Self {
        Self::with_cache(store.into(), NetworkCache::new())
    }

    /// An engine that keeps built routing networks and contraction hierarchies in `dir`, so
    /// they survive a restart. Every write must go through this engine (`load`, `load_quads`,
    /// `update`): writes made directly on the store would leave saved networks stale.
    pub fn with_network_dir(
        store: impl Into<Dataset>,
        dir: impl Into<std::path::PathBuf>,
    ) -> Result<Self, Error> {
        Ok(Self::with_cache(
            store.into(),
            NetworkCache::persistent(dir)?,
        ))
    }

    fn with_cache(store: Dataset, networks: NetworkCache) -> Self {
        // Here, as a query on ids compares times without making an evaluator (#2241).
        spareval::set_undecided_times_handler(tripletrail_geo::undecided_times);
        let networks = Arc::new(networks);
        let pgr = PgrService::new(store.clone(), Arc::clone(&networks), geo_evaluator);
        let st = StService::new(store.clone(), geo_evaluator);
        let window = WindowService::new(store.clone(), geo_evaluator);
        let spatial = Arc::new(SpatialState::default());
        spatial.indexed_at.store(u64::MAX, Ordering::SeqCst);
        if let Dataset::TripleTrail(s) = &store {
            // Each checkpoint saves the index beside it, when the index holds its quads (#491).
            let state = Arc::downgrade(&spatial);
            s.on_checkpoint(Arc::new(move |store, dir, key| {
                let Some(state) = state.upgrade() else {
                    return;
                };
                // Only the index is taken under the writer's lock: it is written after, on a
                // thread of its own, or linked from the last checkpoint's when it is unchanged.
                let job = {
                    let index = state.index.lock_unpoisoned();
                    if state.indexed_at.load(Ordering::SeqCst) != store.generation() {
                        return;
                    }
                    index.clone().map(|index| SaveJob {
                        _store: store.clone(),
                        index,
                        generation: state.generation.load(Ordering::SeqCst),
                        dir: dir.to_path_buf(),
                        key,
                    })
                };
                if let Some(job) = job {
                    save_index(&state, job);
                }
            }));
        }
        spatial.enabled.store(true, Ordering::Relaxed);
        spatial.costed.store(true, Ordering::Relaxed);
        spatial.sweep.store(true, Ordering::Relaxed);
        Self {
            _saves: Arc::new(SavesWait(Arc::clone(&spatial))),
            store,
            networks,
            pgr,
            st,
            window,
            spatial,
            results: Arc::default(),
            statistics: Arc::default(),
            profile: Arc::default(),
            cancellation: None,
            fx: None,
            fx_graphs: Arc::default(),
            #[cfg(feature = "remote-service")]
            remote: None,
            functions: Arc::default(),
            text: text_build::Kept::default(),
            text_properties: Arc::new(Mutex::new(text::default_properties())),
            text_views: Arc::default(),
            service_dataset: None,
            service_limited: false,
            service_rows: None,
            write_check: Arc::default(),
            text_view_work: Arc::default(),
            vectors: Arc::default(),
            vector_graph_min: Arc::new(std::sync::atomic::AtomicUsize::new(vector::GRAPH_MIN)),
            time_offset: Arc::new(std::sync::atomic::AtomicI64::new(0)),
            validity: Arc::default(),
            cosine_orders: Arc::new(AtomicU64::new(0)),
            view_shortcuts: Arc::new(AtomicU64::new(0)),
            view_filters: Arc::new(Mutex::new(Vec::new())),
            udf: Arc::default(),
            strict_crs: false,
        }
    }

    /// The same engine, also answering `SERVICE <x-sparql-anything:…>` calls (the Facade-X
    /// view of CSV, JSON and other files, see [`tripletrail_fx`]) from the files `config`
    /// allows. Without it those calls fail. The `fx:` functions work either way.
    pub fn with_fx(&self, config: FxConfig) -> Self {
        Self {
            fx: Some(FxService::with_backend(config, FxBackend)),
            ..self.clone()
        }
    }

    /// The same engine, also reading `bytes` as `SERVICE <x-sparql-anything:location=upload:NAME>`
    /// (the Import page): a file held in memory, for this engine only. Without Facade-X files
    /// ([`Engine::with_fx`]), the service reads the upload and nothing else: no files, no URLs,
    /// limits that may only be lowered.
    pub fn with_upload(&self, name: &str, bytes: Arc<[u8]>) -> Result<Self, Error> {
        let fx = match &self.fx {
            Some(fx) => fx.clone(),
            None => FxService::with_backend(
                FxConfig {
                    allowed: Some(Vec::new()),
                    fixed_limits: true,
                    ..FxConfig::default()
                },
                FxBackend,
            ),
        };
        let fx = fx
            .with_upload(name, bytes)
            .map_err(|e| Error::Request(e.to_string()))?;
        Ok(Self {
            fx: Some(fx),
            ..self.clone()
        })
    }

    /// Gives the Facade-X graph that `SERVICE <iri>` reads to `each`, without a query: a CSV
    /// source in parts of some rows, another at once (see [`FxService::parts`]). It ends with
    /// this engine's queries: once its cancellation token fires, or past the query memory.
    pub fn fx_parts(
        &self,
        iri: &str,
        each: &mut dyn FnMut(&tripletrail_fx::FxGraph),
    ) -> Result<(), Error> {
        let fx = self
            .fx
            .as_ref()
            .ok_or_else(|| Error::Request("This engine reads no Facade-X sources".to_owned()))?;
        self.within_limits(|| {
            fx.parts(iri, &mut |graph| {
                each(graph);
                Ok(())
            })
        })?
        .map_err(|e| Error::Request(e.to_string()))
    }

    /// What was found in the Facade-X sources read since the last call that their reader should
    /// know, though they were read (see [`FxService::take_warnings`]).
    pub fn take_fx_warnings(&self) -> Vec<String> {
        self.fx
            .as_ref()
            .map(FxService::take_warnings)
            .unwrap_or_default()
    }

    /// The same engine, reading `GRAPH <iri>` as `SERVICE <service>` for each `(iri, service)`
    /// of `graphs` (named virtual graphs, #216): a query names a Facade-X source as a graph,
    /// without writing the SERVICE. Not for callers with access to only some graphs, who may
    /// not call a SERVICE: for them `GRAPH <iri>` reads the store as usual.
    pub fn with_fx_graphs(&self, graphs: impl IntoIterator<Item = (NamedNode, NamedNode)>) -> Self {
        Self {
            fx_graphs: Arc::new(graphs.into_iter().collect()),
            ..self.clone()
        }
    }

    /// The same engine, also answering `SERVICE <https://…>` calls to the remote SPARQL
    /// endpoints `config` allows (#192). Without it, or for an endpoint not on its list, those
    /// calls fail (`SERVICE SILENT` then adds nothing).
    #[cfg(feature = "remote-service")]
    pub fn with_remote_services(&self, config: remote::RemoteConfig) -> Self {
        Self {
            remote: (!config.allow.is_empty()).then(|| remote::RemoteService::new(config)),
            ..self.clone()
        }
    }

    /// The same engine with the user-defined functions `functions` (`sh:SPARQLFunction`s,
    /// see [`udf`]) in place of its own: queries, updates, rules and constraints can call
    /// them by their IRIs.
    pub fn with_functions(&self, functions: udf::Functions) -> Self {
        Self {
            udf: Arc::new(functions),
            ..self.clone()
        }
    }

    /// The same engine with its user-defined functions and the `sh:SPARQLFunction`s of
    /// `triples` (those of `triples` win where both define one).
    pub fn with_functions_from(
        &self,
        triples: impl IntoIterator<Item = oxigraph::model::Triple>,
    ) -> Result<Self, udf::FunctionError> {
        let added = udf::Functions::from_triples(triples)?;
        if added.is_empty() {
            return Ok(self.clone());
        }
        Ok(self.with_functions(self.udf.merged(&added)?))
    }

    /// The user-defined functions (see [`Engine::with_functions`]).
    pub fn functions(&self) -> &udf::Functions {
        &self.udf
    }

    /// Replaces the calls of inlinable user-defined functions by their expressions; returns
    /// whether `query` still calls one.
    pub(crate) fn inline_functions(&self, query: &mut spargebra::Query) -> bool {
        self.udf.inline(query)
    }

    /// The same engine (same store, caches and settings) with queries and updates that stop
    /// with an error once `token` is cancelled, e.g. by a timeout.
    pub fn with_cancellation_token(&self, token: CancellationToken) -> Self {
        // A memory limit set before (`with_query_memory`) stays with the new token.
        let token = match &self.cancellation {
            Some(old) if token.memory_limit() == 0 && old.memory_limit() > 0 => {
                token.with_memory_limit(old.memory_limit())
            }
            _ => token,
        };
        Self {
            cancellation: Some(token),
            ..self.clone()
        }
    }

    /// The same engine with a cancellation token of its own, cancelled too when the token it
    /// had is (#878), and that token: for a query with a timeout of its own that also stops
    /// with the request it runs for. The memory limit stays.
    pub fn with_child_cancellation(&self) -> (Self, CancellationToken) {
        let token = self
            .cancellation
            .as_ref()
            .map_or_else(CancellationToken::new, CancellationToken::child);
        (
            Self {
                cancellation: Some(token.clone()),
                ..self.clone()
            },
            token,
        )
    }

    /// The same engine with queries whose intermediate rows may take at most `bytes` (#189),
    /// below the process's [`set_query_memory`]: a hash join of the evaluator past it fails
    /// the query with [`QueryEvaluationError::MemoryLimit`](oxigraph::sparql::QueryEvaluationError),
    /// and a join on term ids past it is evaluated row by row instead. For a limit per dataset
    /// or per request; 0 keeps the process's limit alone.
    pub fn with_query_memory(&self, bytes: usize) -> Self {
        let token = self.cancellation.clone().unwrap_or_default();
        Self {
            cancellation: Some(token.with_memory_limit(bytes)),
            ..self.clone()
        }
    }

    /// The same engine with `geof:` tests and distances between geometries in different
    /// CRSs an error (`strict`), as the PostGIS-style `st:` functions always are and as
    /// before 0.4.0, or computed in the first geometry's CRS (the default, #525). The
    /// setting is this engine's (and its clones'): another engine in the process keeps its
    /// own (#564). `tripletrail serve --strict-crs` sets it on every dataset.
    pub fn with_strict_crs(&self, strict: bool) -> Self {
        Self {
            strict_crs: strict,
            ..self.clone()
        }
    }

    /// Whether this engine refuses geometries in different CRSs ([`Engine::with_strict_crs`]).
    pub fn strict_crs(&self) -> bool {
        self.strict_crs
    }

    /// Runs `f` with `hints` in force, the id joins limited to this engine's query memory
    /// ([`Engine::with_query_memory`]) and its CRS setting ([`Engine::with_strict_crs`]), on
    /// this thread.
    fn scope<R>(&self, hints: Hints, f: impl FnOnce() -> R) -> R {
        let memory = self
            .cancellation
            .as_ref()
            .map_or(0, CancellationToken::memory_limit);
        tripletrail_geo::with_strict_crs(self.strict_crs, || {
            hints::scope(hints, || tripletrail_store::with_join_memory(memory, f))
        })
    }

    /// The store the data lives in.
    pub fn store(&self) -> &Dataset {
        &self.store
    }

    pub fn networks(&self) -> &NetworkCache {
        &self.networks
    }

    /// Counts what a result keeps besides the query's own rows, against the limit of this
    /// engine's queries.
    pub fn held_rows(&self) -> pgr::held::HeldRows {
        pgr::held::HeldRows::new(self.cancellation.as_ref())
    }

    /// Timings of the most recent routing call.
    pub fn last_routing_stats(&self) -> tripletrail_pgr::QueryStats {
        self.pgr.last_stats()
    }

    /// An evaluator with every geo function and the pgr SERVICE registered. Keep
    /// [`extension_functions`], [`extension_aggregates`] and [`extension_services`] in step
    /// with what this registers.
    pub fn evaluator(&self) -> SparqlEvaluator {
        // A function it does not know is an error for each row, its value unbound, as in Jena
        // (#897): the query used to fail with a 500. The log says so once for each query that
        // calls it, with the nearest name it knows. `tt:` and `st:` names were refused before.
        static UNKNOWN: std::sync::Once = std::sync::Once::new();
        UNKNOWN.call_once(|| {
            spareval::set_unknown_function_handler(Box::new(|name, known| {
                tripletrail_geo::messages::warning(format_args!(
                    "tripletrail: {}",
                    misspelt::unknown_function(name.as_str(), known.map(|n| n.as_str()))
                ));
            }));
        });
        let functions = self.functions.get_or_init(|| {
            // On the tripletrail store, functions read the geometries it keeps parsed by term
            // id. They stop with the query that calls them, whichever it is.
            let cancel: tripletrail_geo::cancel::Check =
                Arc::new(spareval::custom_function_call_cancelled);
            let mut evaluator = tripletrail_geo::register_with(
                SparqlEvaluator::new(),
                self.geometry_source(),
                Some(cancel),
            );
            for (name, make) in tripletrail_geo::aggregate_functions() {
                if let Some((both, _)) = BOTH.iter().find(|(_, agg)| st_name(agg) == name) {
                    evaluator = evaluator.with_custom_aggregate_function(st_name(both), make);
                }
            }
            let mut evaluator = tripletrail_fx::register_functions(evaluator);
            let temporal = temporal::functions(Arc::clone(&self.time_offset));
            for (name, f) in xfn::functions()
                .into_iter()
                .chain(ttfn::functions())
                .chain(temporal)
            {
                evaluator = evaluator.with_custom_function(name, move |args| f(args));
            }
            for (name, make) in statagg::aggregates() {
                evaluator = evaluator.with_custom_aggregate_function(name, make);
            }
            evaluator = evaluator.with_custom_aggregate_function(
                NamedNode::new_unchecked(owltime::PARTS),
                owltime::aggregate(Arc::clone(&self.time_offset)),
            );
            evaluator
                .with_custom_function(NamedNode::new_unchecked(statagg::ARGUMENTS), statagg::pack)
        });
        let services = Services {
            fx: self.fx.clone(),
            #[cfg(feature = "remote-service")]
            remote: self.remote.clone(),
            cancellation: self.cancellation.clone(),
        };
        let mut evaluator = functions.clone();
        for f in self.udf.iter() {
            // The body is a query of its own: the calling query's dataset is not its.
            let engine = match &self.service_dataset {
                Some(_) if !self.service_limited => Self {
                    service_dataset: None,
                    ..self.clone()
                },
                _ => self.clone(),
            };
            let f = Arc::clone(f);
            evaluator = evaluator
                .with_custom_function(f.iri.clone(), move |args| udf::call(&engine, &f, args));
        }
        // They may be called while the results are read, when the tables that the spatial
        // rewrite put in their sub-selects are no longer registered.
        let tables = tripletrail_store::HeldTables::of_thread();
        let sub_selects = self.sub_selects();
        let evaluator = evaluator
            .with_service_handler(
                NamedNode::new_unchecked(PGR_SERVICE),
                WithTables(
                    self.pgr_service().with_sub_selects(sub_selects.clone()),
                    tables.clone(),
                ),
            )
            .with_service_handler(
                NamedNode::new_unchecked(ST_SERVICE),
                WithTables(
                    self.st_service().with_sub_selects(sub_selects.clone()),
                    tables.clone(),
                ),
            )
            .with_service_handler(
                NamedNode::new_unchecked(WINDOW_SERVICE),
                WithTables(
                    self.window_service().with_sub_selects(sub_selects.clone()),
                    tables.clone(),
                ),
            )
            .with_service_handler(NamedNode::new_unchecked(PATH_SERVICE), {
                let path = PathService::new(
                    self.store.clone(),
                    geo_evaluator,
                    self.union_default_graph(),
                    self.cancellation.clone(),
                )
                .with_sub_selects(sub_selects);
                let path = match &self.service_dataset {
                    Some(d) => path.with_dataset(d.clone()),
                    None => path,
                };
                let path = match &self.service_rows {
                    Some(r) => path.with_rows(r.clone()),
                    None => path,
                };
                WithTables(path, tables)
            })
            .with_default_service_handler(services);
        // `#pragma tt.optimizer off` (#238): the joins in the written order.
        let evaluator = if Hints::current().optimizer_off {
            evaluator.without_optimizations()
        } else {
            evaluator
        };
        match &self.cancellation {
            Some(token) => evaluator.with_cancellation_token(token.clone()),
            None => evaluator,
        }
    }

    /// The planning of the sub-selects inside the built-in services: as that of a query on its
    /// own, but for the spatial rewrite, which took them with the query around them. The hints
    /// of the query being prepared hold for them.
    fn sub_selects(&self) -> SubSelects {
        if self.store.kind() != "tripletrail" {
            return SubSelects::default();
        }
        // They are evaluated while the results are read, maybe on another thread.
        let (engine, hints) = (self.clone(), Hints::current());
        SubSelects::new(move |query, base, rows, dataset| {
            engine.scope(hints, || {
                // The stored default graph by its name: the evaluator alone reads it (#706).
                if names_stored_default_graph(&query, dataset) {
                    return Ok(Planned::Query(query));
                }
                let shown = match rows {
                    Some(rows) => base.clone().with_rows(Some(Arc::clone(rows))),
                    None => base.clone(),
                };
                let query = zero_length::rewrite(query, &shown, dataset);
                let query = equality::rewrite_query(query, &resources(&shown));
                let planned = engine.view_shortcuts(query, base, rows, dataset);
                if engine.is_cancelled() {
                    return Err(oxigraph::sparql::QueryEvaluationError::Cancelled);
                }
                Ok(match planned {
                    Viewed::Query(query) => Planned::Query(plan::plan_query(query)),
                    Viewed::Answer(answer) => Planned::Answer(answer),
                })
            })
        })
    }

    /// Whether the spatial rewrite runs: switched on, and not turned off by
    /// `#pragma tt.spatial-rewrite off` (#238).
    fn spatial_rewrite_on(&self) -> bool {
        self.spatial.enabled.load(Ordering::Relaxed) && !Hints::current().spatial_rewrite_off
    }

    /// The graphs the built-in services read: the caller's ([`Engine::service_dataset`]),
    /// else the union of all graphs when that is the default graph (#861), else `None` for
    /// the default graph.
    fn services_dataset(&self) -> Option<QueryDataset> {
        self.service_dataset
            .clone()
            .or_else(|| self.union_dataset())
    }

    /// The `st:` SERVICE, its sub-selects stopping with this engine's cancellation token and
    /// reading [`Engine::service_dataset`].
    fn st_service(&self) -> StService {
        let st = match &self.cancellation {
            Some(token) => self.st.with_cancellation_token(token.clone()),
            None => self.st.clone(),
        };
        let st = match self.services_dataset() {
            Some(d) => st.with_dataset(d),
            None => st,
        };
        match &self.service_rows {
            Some(r) => st.with_rows(r.clone()),
            None => st,
        }
    }

    /// The window SERVICE, its sub-selects stopping with this engine's cancellation token and
    /// reading [`Engine::service_dataset`].
    fn window_service(&self) -> WindowService {
        let window = match &self.cancellation {
            Some(token) => self.window.with_cancellation_token(token.clone()),
            None => self.window.clone(),
        };
        let window = match self.services_dataset() {
            Some(d) => window.with_dataset(d),
            None => window,
        };
        match &self.service_rows {
            Some(r) => window.with_rows(r.clone()),
            None => window,
        }
    }

    /// The pgr SERVICE, stopping with this engine's cancellation token and reading
    /// [`Engine::service_dataset`].
    fn pgr_service(&self) -> PgrService {
        let pgr = match &self.cancellation {
            Some(token) => self.pgr.with_cancellation_token(token.clone()),
            None => self.pgr.clone(),
        };
        // The union of all graphs as the default graph is no caller's limit: the shape
        // filters then read every graph (#949).
        let pgr = match &self.service_dataset {
            Some(d) if self.service_limited => pgr.with_dataset(d.clone()),
            Some(d) => pgr.with_query_dataset(d.clone()),
            None if self.reads_named_graphs_as_default() => pgr.with_union_default_graph(),
            None => pgr,
        };
        match &self.service_rows {
            Some(r) => pgr.with_rows(r.clone()),
            None => pgr,
        }
    }

    /// The store's parsed geometries, if it keeps them (the tripletrail store).
    fn geometry_source(&self) -> Option<Arc<tripletrail_geo::GeometrySource>> {
        if self.store.kind() != "tripletrail" {
            return None;
        }
        let store = self.store.clone();
        Some(Arc::new(move |l: &oxigraph::model::Literal| {
            store.geometry(l.as_ref().into())
        }))
    }

    /// A SPARQL parser that knows the custom aggregates. Bit `i` of `aggregates` says that name
    /// `i` of [`BOTH`] is the aggregate of one argument rather than the function.
    fn parser(aggregates: usize) -> spargebra::SparqlParser {
        // Built once (#971): the registries of custom aggregates took 8 % of a small query.
        static PARSERS: [std::sync::OnceLock<spargebra::SparqlParser>; 1 << BOTH.len()] =
            [const { std::sync::OnceLock::new() }; 1 << BOTH.len()];
        PARSERS[aggregates]
            .get_or_init(|| Self::build_parser(aggregates))
            .clone()
    }

    fn build_parser(aggregates: usize) -> spargebra::SparqlParser {
        let mut parser = spargebra::SparqlParser::new().with_aggregate_arguments(
            NamedNode::new_unchecked(statagg::ARGUMENTS),
            statagg::taking_arguments(),
        );
        for (name, _) in tripletrail_geo::aggregate_functions() {
            parser = parser.with_custom_aggregate_function(name);
        }
        for (name, _) in statagg::aggregates() {
            parser = parser.with_custom_aggregate_function(name);
        }
        for (i, (name, _)) in BOTH.iter().enumerate() {
            if aggregates & (1 << i) != 0 {
                parser = parser.with_custom_aggregate_function(st_name(name));
            }
        }
        parser
    }

    /// Parses `text` with the names of [`BOTH`] as aggregates. If that fails, those it uses are
    /// tried as functions, as few as possible (a SPARQL name is either an aggregate or a
    /// function in one query, but each name has its own answer).
    fn parse_as<T>(
        text: &str,
        base: Option<&str>,
        parse: impl Fn(spargebra::SparqlParser, &str) -> Result<T, spargebra::SparqlSyntaxError>,
    ) -> Result<T, Error> {
        let all = (1_usize << BOTH.len()) - 1;
        let error = match parse(Self::parser_with_base(all, base)?, text) {
            Ok(parsed) => return Ok(parsed),
            Err(e) if e.is_too_large() => return Err(e.into()),
            Err(e) => e,
        };
        // An IRI may spell a name with escapes.
        let used = |i: usize| text.contains(BOTH[i].0) || text.contains('\\');
        let used: usize = (0..BOTH.len()).filter(|&i| used(i)).map(|i| 1 << i).sum();
        let mut functions: Vec<usize> = (1..=all).filter(|f| f & !used == 0).collect();
        functions.sort_by_key(|f| f.count_ones());
        for functions in functions {
            if let Ok(parsed) = parse(Self::parser_with_base(all & !functions, base)?, text) {
                return Ok(parsed);
            }
        }
        Err(error.into())
    }

    /// Parses a query; see [`Engine::parse_as`] for the names that are an aggregate or a function.
    ///
    /// Calls of XPath, Jena and `tt:` functions that rewrite to built-ins, and property
    /// functions, are rewritten here (see [`xfn`]), before the other rewrites read the
    /// query's triple patterns. Planning rewrites them again for queries parsed elsewhere.
    fn parse_query(query: &str) -> Result<spargebra::Query, Error> {
        Self::parse_query_with_base(query, None)
    }

    fn parse_query_with_base(query: &str, base: Option<&str>) -> Result<spargebra::Query, Error> {
        let defined = hints::without_defines(query).map_err(Error::Request)?;
        let query = defined.as_ref().map_or(query, |(rest, _)| rest.as_str());
        let query_text = query;
        let mut query = Self::parse_as(query, base, |parser, text| parser.parse_query(text))?;
        if query_text.contains(hints::BLAZEGRAPH) {
            hints::strip_query(&mut query);
        }
        Ok(xfn::alias_query(query))
    }

    fn parser_with_base(
        aggregates: usize,
        base: Option<&str>,
    ) -> Result<spargebra::SparqlParser, Error> {
        let parser = Self::parser(aggregates);
        match base {
            Some(base) => parser
                .with_base_iri(base)
                .map_err(|e| Error::Request(format!("base IRI <{base}>: {e}"))),
            None => Ok(parser),
        }
    }

    fn parse_update(update: &str) -> Result<spargebra::Update, Error> {
        Self::parse_update_with_base(update, None)
    }

    fn parse_update_with_base(
        update: &str,
        base: Option<&str>,
    ) -> Result<spargebra::Update, Error> {
        let defined = hints::without_defines(update).map_err(Error::Request)?;
        let update = defined.as_ref().map_or(update, |(rest, _)| rest.as_str());
        let update_text = update;
        let mut update = Self::parse_as(update, base, |parser, text| parser.parse_update(text))?;
        if update_text.contains(hints::BLAZEGRAPH) {
            hints::strip_update(&mut update);
        }
        Ok(xfn::alias_update(update))
    }

    /// Parses a query the way [`Engine::query`] does, without evaluating it: `Ok` when it
    /// would be accepted. The conformance runner's syntax tests use it.
    pub fn check_query(query: &str) -> Result<(), Error> {
        Self::parse_query(query).map(|_| ())
    }

    /// Parses an update the way [`Engine::update`] does, without running it.
    pub fn check_update(update: &str) -> Result<(), Error> {
        Self::parse_update(update).map(|_| ())
    }

    /// As [`Engine::check_update`], with values for its variables
    /// ([`UpdateOptions::substitutions`]). Those of variables the update does not have are
    /// taken out of `substitutions`, for a protocol that ignores them. A `LOAD`, which running
    /// the update would refuse, is an error here too. `in_sub_selects` is
    /// [`UpdateOptions::substitute_in_sub_selects`].
    pub fn check_bound_update(
        update: &str,
        substitutions: &mut Vec<(Variable, Term)>,
        in_sub_selects: bool,
    ) -> Result<(), Error> {
        let update = Self::parse_update(update)?;
        refuse_load(&update)?;
        bindings::keep_used(&update, substitutions, in_sub_selects)
    }

    /// Whether every operation of `update` only removes data: `DELETE DATA`, `DELETE WHERE`,
    /// `DELETE` without `INSERT`, `CLEAR` and `DROP`. False when it does not parse. A server
    /// lets such updates through when a dataset is over its storage quota.
    pub fn update_only_removes(update: &str) -> bool {
        use spargebra::GraphUpdateOperation as Op;
        Self::parse_update(update).is_ok_and(|u| {
            u.operations.iter().all(|op| match op {
                Op::DeleteData { .. } | Op::Clear { .. } | Op::Drop { .. } => true,
                Op::DeleteInsert { insert, .. } => insert.is_empty(),
                Op::InsertData { .. } | Op::Load { .. } | Op::Create { .. } => false,
            })
        })
    }

    /// [`Engine::query`] on `snapshot`, a snapshot of this engine's tripletrail store taken
    /// earlier, without the result cache: what a query whose snapshot was taken before a
    /// write and read after it answers (#328), for tests. Only the parts of the evaluation
    /// that read the query's snapshot (not the spatial index, say) answer for it.
    #[doc(hidden)]
    pub fn query_on(
        &self,
        snapshot: Snapshot,
        query: &str,
    ) -> Result<QueryResults<'static>, Error> {
        with_pinned(snapshot, || self.query(query))
    }

    /// [`Engine::evaluator`], whose user-defined functions read `snapshot`.
    fn evaluator_on(&self, snapshot: &Snapshot) -> SparqlEvaluator {
        let mut evaluator = self.evaluator();
        for f in self.udf.iter() {
            let (engine, f, snapshot) = (self.clone(), Arc::clone(f), snapshot.clone());
            evaluator = evaluator.with_custom_function(f.iri.clone(), move |args| {
                with_pinned(snapshot.clone(), || udf::call(&engine, &f, args))
            });
        }
        evaluator
    }

    pub fn query(&self, query: &str) -> Result<QueryResults<'static>, Error> {
        self.query_with_options(query, QueryOptions::default())
    }

    /// [`Engine::query_with_options`] for a query already parsed, without the result cache: the
    /// constraints of a validation, whose focus nodes are in the query (#1706).
    pub(crate) fn query_algebra(
        &self,
        query: spargebra::Query,
        options: QueryOptions,
    ) -> Result<QueryResults<'static>, Error> {
        let hints = Hints {
            result_cache_off: true,
            ..Hints::default()
        };
        let reading = self.reading();
        self.scope(hints, || self.query_parsed(query, options))
            .map(|(r, _)| Self::holding(self.in_crs_setting(r), reading))
    }

    /// Evaluates a query with [`QueryOptions`]: another dataset than the store's default
    /// one, and variables bound to values before evaluation.
    pub fn query_with_options(
        &self,
        query: &str,
        options: QueryOptions,
    ) -> Result<QueryResults<'static>, Error> {
        self.query_with_cache_status(query, options).map(|(r, _)| r)
    }

    /// [`Engine::query_with_options`], and whether the result cache answered it (see
    /// [`Engine::set_result_cache`]).
    pub fn query_with_cache_status(
        &self,
        query: &str,
        options: QueryOptions,
    ) -> Result<(QueryResults<'static>, CacheStatus), Error> {
        let hints = Hints::parse(query).map_err(Error::Request)?;
        let reading = self.reading();
        self.scope(hints, || self.query_hinted(query, options))
            .map(|(r, status)| (Self::holding(self.in_crs_setting(r), reading), status))
    }

    /// A read of the store that an online compaction waits for (see
    /// [`tripletrail_store::Store::reading`]): a query looks ids of its view up in what the
    /// engine derived from the data (the spatial index, say), which a compaction drops.
    ///
    /// A write brings that up to date from the ids its commit changed, so it holds one from
    /// before the commit until then (#1611). It takes it in its transaction: a compaction
    /// replaces the data under the writer lock, so there it never has to wait, and a write
    /// that waits for the lock holds up no compaction. Only an update takes it before, since
    /// its rewrite reads the index too.
    fn reading(&self) -> Option<tripletrail_store::Reading> {
        match &self.store {
            Dataset::TripleTrail(store) => Some(store.reading()),
            Dataset::Oxigraph(_) => None,
        }
    }

    /// `results`, holding `reading` until they are read or dropped.
    fn holding(
        results: QueryResults<'static>,
        reading: Option<tripletrail_store::Reading>,
    ) -> QueryResults<'static> {
        let Some(reading) = reading else {
            return results;
        };
        match results {
            QueryResults::Solutions(mut solutions) => {
                let variables: Arc<[Variable]> = solutions.variables().into();
                let attachment = solutions.attachment().cloned();
                let read = QuerySolutionIter::new(
                    variables,
                    std::iter::from_fn(move || {
                        let _held = &reading;
                        solutions.next()
                    }),
                );
                QueryResults::Solutions(match attachment {
                    Some(a) => read.with_attachment(a),
                    None => read,
                })
            }
            QueryResults::Graph(mut triples) => QueryResults::Graph(
                oxigraph::sparql::QueryTripleIter::new(std::iter::from_fn(move || {
                    let _held = &reading;
                    triples.next()
                })),
            ),
            boolean => boolean,
        }
    }

    /// Compacts the dictionary of the store on disk while it serves (#760, decision record
    /// 0013): see [`tripletrail_store::Store::compact_online`]. Everything derived from the
    /// data by id (spatial index, routing graphs, cached results, ranges...) is dropped as
    /// the data is replaced, and built again on use; queries running then are waited for.
    pub fn compact(
        &self,
        options: &tripletrail_store::OnlineCompaction,
        progress: &mut dyn FnMut(&str),
    ) -> Result<tripletrail_store::OnlineOutcome, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Compaction needs the tripletrail store".to_owned(),
            ));
        };
        store
            .compact_online(options, progress, &mut || self.invalidate())
            .map_err(|e| Error::Dataset(DatasetError::Store(e)))
    }

    /// Parses `query` once, to run it many times with new values for its variables
    /// ([`Engine::query_prepared`]): the way to pass caller values into a query without writing them
    /// into its text. Hints (`#pragma tt.…`) and the base IRI are read here.
    pub fn prepare_query(
        &self,
        query: &str,
        base_iri: Option<&str>,
    ) -> Result<PreparedQuery, Error> {
        let hints = Hints::parse(query).map_err(Error::Request)?;
        let validity = self.validity();
        let offset = self.time_offset();
        let parsed = validity::scoped(Arc::clone(&validity), offset, || {
            Self::parse_query_with_base(query, base_iri)
        })?;
        Ok(PreparedQuery {
            query: parsed,
            hints,
            text: query.to_owned(),
            base_iri: base_iri.map(str::to_owned),
            validity,
            offset,
        })
    }

    /// Runs a [prepared](Engine::prepare_query) query, with `options.substitutions` bound before
    /// evaluation (each a variable of the query). As [`Engine::query_with_options`]; the
    /// base IRI of `options` is ignored, the query having been parsed already.
    pub fn query_prepared(
        &self,
        prepared: &PreparedQuery,
        options: QueryOptions,
    ) -> Result<QueryResults<'static>, Error> {
        let reading = self.reading();
        // Parsed with other validity declarations or another time offset (#302): parse it
        // again with these.
        let validity = self.validity();
        let offset = self.time_offset();
        let query = if Arc::ptr_eq(&validity, &prepared.validity) && offset == prepared.offset {
            prepared.query.clone()
        } else {
            validity::scoped(validity, offset, || {
                Self::parse_query_with_base(&prepared.text, prepared.base_iri.as_deref())
            })?
        };
        self.scope(prepared.hints, || {
            self.query_parsed(query, options).map(|(r, _)| r)
        })
        .map(|r| Self::holding(self.in_crs_setting(r), reading))
    }

    /// `results`, read in this engine's CRS setting ([`Engine::with_strict_crs`]): solutions
    /// and triples are evaluated as they are read, after [`Engine::scope`] has ended, so each
    /// read is put back in the setting. The default setting needs nothing: a lenient engine's
    /// results read inside a strict engine's scope, on the same thread, would be evaluated
    /// strictly, which nothing does today.
    fn in_crs_setting(&self, results: QueryResults<'static>) -> QueryResults<'static> {
        if !self.strict_crs {
            return results;
        }
        match results {
            QueryResults::Solutions(mut solutions) => {
                let variables: Arc<[Variable]> = solutions.variables().into();
                let attachment = solutions.attachment().cloned();
                let read = QuerySolutionIter::new(
                    variables,
                    std::iter::from_fn(move || {
                        tripletrail_geo::with_strict_crs(true, || solutions.next())
                    }),
                );
                QueryResults::Solutions(match attachment {
                    Some(a) => read.with_attachment(a),
                    None => read,
                })
            }
            QueryResults::Graph(mut triples) => {
                QueryResults::Graph(oxigraph::sparql::QueryTripleIter::new(std::iter::from_fn(
                    move || tripletrail_geo::with_strict_crs(true, || triples.next()),
                )))
            }
            boolean => boolean,
        }
    }

    fn query_hinted(
        &self,
        query: &str,
        options: QueryOptions,
    ) -> Result<(QueryResults<'static>, CacheStatus), Error> {
        let query =
            self.with_validity(|| Self::parse_query_with_base(query, options.base_iri.as_deref()))?;
        self.query_parsed(query, options)
    }

    fn query_parsed(
        &self,
        mut query: spargebra::Query,
        mut options: QueryOptions,
    ) -> Result<(QueryResults<'static>, CacheStatus), Error> {
        // The caller's values in place of their variables (#1522), before the checks and
        // rewrites below read the query: they see the values, and the shortcuts apply.
        let values = std::mem::take(&mut options.substitutions);
        bindings::bind_query(&mut query, &values, options.substitute_in_sub_selects)?;
        // An outer variable that a sub-select under LATERAL does not see (#1997), for who asks.
        if let Some(notes) = tripletrail_geo::mixed_crs_notes()
            && let Some(text) = lateral_scope::warning(&query)
        {
            notes.note_query(text);
        }
        // A misspelt TripleTrail function or property function is refused, naming the
        // nearest one (#723), rather than matching nothing or failing as unsupported.
        misspelt::check(
            &query,
            &|iri| self.udf.iter().any(|f| f.iri.as_str() == iri),
            &|iri| self.has_predicate(iri),
        )
        .map_err(Error::Request)?;
        // A user-defined function that is not inlined reads the store from its own query,
        // which the result cache cannot see: such queries are not cached.
        let calls_functions = self.inline_functions(&mut query);
        // Such a function reads the whole store: not for callers who may read only some of
        // it (as SERVICE).
        if calls_functions
            && (options.readable.is_some() || options.rows.is_some() || options.row_rules.is_some())
        {
            return Err(Error::Forbidden(FUNCTIONS_REFUSED.to_owned()));
        }
        // Callers with access to only some graphs, or under row rules, may not call a SERVICE:
        // for them `GRAPH <iri>` reads the store.
        if options.readable.is_none() && options.rows.is_none() && options.row_rules.is_none() {
            self.virtual_graphs(&mut query);
        }
        if let Some(readable) = &options.readable {
            let dataset = readable.narrow(&query, options.dataset.as_ref())?;
            if self.service_dataset.is_none() && query.to_string().contains("SERVICE ") {
                // The st: and window: services read the same graphs as the query.
                let scoped = Self {
                    service_dataset: Some(dataset.clone()),
                    service_limited: true,
                    ..self.clone()
                };
                options.dataset = Some(dataset);
                return scoped.query_narrowed(query, options, calls_functions);
            }
            options.dataset = Some(dataset);
        } else if let Some(scoped) = self.on_query_dataset(&query, options.dataset.as_ref()) {
            return scoped.query_narrowed(query, options, calls_functions);
        }
        self.query_narrowed(query, options, calls_functions)
    }

    /// This engine with its services reading `dataset`, that of the operation that calls them.
    fn with_service_dataset(&self, mut dataset: QueryDataset) -> Self {
        tripletrail_store::read_stored_default_graph(&mut dataset);
        Self {
            service_dataset: Some(dataset),
            service_limited: false,
            ..self.clone()
        }
    }

    /// [`Engine::with_service_dataset`] for a query that calls a service and has a dataset:
    /// `given` (the protocol's), else its own `FROM` (#2033). `None` when there is nothing to
    /// change, or a caller's limit or the query around this one set it already.
    fn on_query_dataset(
        &self,
        query: &spargebra::Query,
        given: Option<&QueryDataset>,
    ) -> Option<Self> {
        if self.service_dataset.is_some() {
            return None;
        }
        let (spargebra::Query::Select { dataset, .. }
        | spargebra::Query::Construct { dataset, .. }
        | spargebra::Query::Describe { dataset, .. }
        | spargebra::Query::Ask { dataset, .. }) = query;
        let dataset = given
            .filter(|d| !d.is_default_dataset())
            .cloned()
            .or_else(|| dataset.clone().map(QueryDataset::from))?;
        query
            .to_string()
            .contains("SERVICE ")
            .then(|| self.with_service_dataset(dataset))
    }

    /// [`Engine::query_hinted`] after the dataset was narrowed to the caller's graphs.
    fn query_narrowed(
        &self,
        query: spargebra::Query,
        mut options: QueryOptions,
        calls_functions: bool,
    ) -> Result<(QueryResults<'static>, CacheStatus), Error> {
        if let Some(rules) = options.row_rules.take() {
            // Even when the rules hide nothing now, the query reads the snapshot they were
            // judged on: an earlier generation's while the filter of the current one is
            // computed (enterprise #110).
            let (snapshot, rows) = self.row_read(&rules)?;
            return Ok((
                self.run_query_rows(query, options, rows, Some(snapshot))?,
                CacheStatus::Bypass,
            ));
        }
        if let Some(rows) = options.rows.take().filter(|r| !r.is_empty()) {
            return Ok((
                self.run_query_rows(query, options, rows, None)?,
                CacheStatus::Bypass,
            ));
        }
        let Some((key, generation)) = self
            .cache_key(&query, &options)
            .filter(|_| !calls_functions)
        else {
            return Ok((self.evaluate(query, options)?, CacheStatus::Bypass));
        };
        if let Some(results) = self.results.get(&key, generation) {
            return Ok((results, CacheStatus::Hit));
        }
        let results = self.evaluate(query, options)?;
        Ok((
            self.results.store(key, generation, results),
            CacheStatus::Miss,
        ))
    }

    /// The result cache's key for a query and the store's write generation, or `None` if
    /// its results are not cached.
    fn cache_key(&self, query: &spargebra::Query, options: &QueryOptions) -> Option<(String, u64)> {
        if self.results.budget() == 0
            || Hints::current().skips_cache()
            // Cached by the store's generation, not that of an older snapshot.
            || PINNED.with(|p| p.borrow().is_some())
            || !matches!(
                query,
                spargebra::Query::Select { .. } | spargebra::Query::Ask { .. }
            )
        {
            return None;
        }
        let Dataset::TripleTrail(store) = &self.store else {
            return None;
        };
        // Read before evaluating: a write during the evaluation makes the entry stale.
        let generation = store.generation();
        let algebra = cache::normalize(&query.to_string());
        if !cache::cacheable(&algebra) {
            return None;
        }
        let flag = |b: &AtomicBool| if b.load(Ordering::Relaxed) { '1' } else { '0' };
        let mut key = format!(
            "{}{}{}{}{}\n{:?}\n{:?}\n",
            flag(&self.spatial.enabled),
            flag(&self.spatial.costed),
            flag(&self.spatial.sweep),
            flag(&self.spatial.union_default_graph),
            if self.strict_crs { '1' } else { '0' },
            options.dataset,
            options.base_iri,
        );
        for (variable, value) in &options.substitutions {
            key.push_str(&format!("{variable}={value}\n"));
        }
        key.push_str(&algebra);
        Some((key, generation))
    }

    /// Keeps the results of repeated `SELECT` and `ASK` queries in memory, up to `bytes` (0,
    /// the default, turns the cache off and empties it). A result is kept once it has been
    /// read to the end, if it takes at most a quarter of the budget; the least recently used
    /// are dropped first. Every write to the store invalidates all of them. Queries calling
    /// `RAND`, `NOW`, `UUID`, `STRUUID` or `BNODE`, or a `SERVICE` other than the engine's own,
    /// are not cached. Only on the tripletrail store.
    pub fn set_result_cache(&self, bytes: usize) {
        self.results.set_budget(bytes);
        if bytes == 0 {
            self.results.clear();
        }
    }

    /// The result cache budget of the engines made from now on, in bytes (0 by default: off).
    /// `tripletrail serve` sets it from `--result-cache-mb`.
    pub fn set_default_result_cache(bytes: usize) {
        cache::DEFAULT_BUDGET.store(bytes, Ordering::Relaxed);
    }

    /// What the result cache holds, and its hits and misses so far.
    pub fn result_cache_stats(&self) -> ResultCacheStats {
        self.results.stats()
    }

    fn evaluate(
        &self,
        mut query: spargebra::Query,
        options: QueryOptions,
    ) -> Result<QueryResults<'static>, Error> {
        self.bind_join(&mut query, &options)?;
        let mut dataset = options.dataset.filter(|d| !d.is_default_dataset());
        if names_stored_default_graph(&query, dataset.as_ref()) {
            // `<urn:x-arq:DefaultGraph>` in `GRAPH`, `FROM` or the protocol's dataset (#706):
            // the store reads it as the stored default graph, which the rewrites and shortcuts
            // that look graphs up by name do not know. The evaluator alone answers it.
            let dataset = dataset.or_else(|| {
                (!has_own_dataset(&query))
                    .then(|| self.union_dataset())
                    .flatten()
            });
            return self.run_query_with(query, dataset.as_ref(), options.substitutions, false);
        }
        // `FROM` one graph as `GRAPH` (#1707). Not for a caller who may read only some graphs:
        // their dataset is what limits them.
        if options.readable.is_none() && one_graph::rewrite(&mut query, dataset.as_ref()) {
            dataset = None;
        }
        if dataset.is_none()
            && !has_own_dataset(&query)
            && let Some(union) = self.union_dataset()
        {
            // The rewrite and the planner as on the default graph (their own queries read
            // the union too), without the shortcuts that read the default graph directly.
            return self.run_query_with(query, Some(&union), options.substitutions, true);
        }
        if dataset.is_some() || !options.substitutions.is_empty() {
            if dataset.is_some() {
                // Marks the query as scoped to a dataset, so the spatial rewrite, the
                // nearest-neighbour path and the parallel aggregates leave the default graph
                // alone; the evaluation dataset is set in `run_query_with`.
                let marker = Some(spargebra::algebra::QueryDataset {
                    default: Vec::new(),
                    named: Some(Vec::new()),
                });
                match &mut query {
                    spargebra::Query::Select { dataset, .. }
                    | spargebra::Query::Construct { dataset, .. }
                    | spargebra::Query::Describe { dataset, .. }
                    | spargebra::Query::Ask { dataset, .. } => *dataset = marker,
                }
            }
            // Queries limited to some graphs (#201) are rewritten from a view of the spatial
            // index holding only their geometries: the index holds every graph's.
            let rewrite = options.readable.is_none();
            if let (Some(readable), Some(dataset)) = (&options.readable, &dataset) {
                return tripletrail_store::table_scope(|| {
                    let query = if text::query_calls_search(&query) {
                        self.search_rewrite(query, Some(dataset))?
                    } else {
                        query
                    };
                    let mut query = self.scoped_spatial_rewrite(query, readable, dataset)?;
                    if options.substitutions.is_empty()
                        && let Dataset::TripleTrail(store) = &self.store
                    {
                        // The marker set above is the query's own dataset: the shortcuts see
                        // the query as one on the default graph, read as `dataset`.
                        let marker = take_dataset(&mut query);
                        let snapshot = store.snapshot();
                        // Zero-length paths from terms the caller's graphs don't hold first,
                        // as under row rules: the shortcuts follow paths from nodes only.
                        query = zero_length::rewrite(query, &snapshot, Some(dataset));
                        query = match self.view_shortcuts(query, &snapshot, None, Some(dataset)) {
                            Viewed::Query(query) => query,
                            Viewed::Answer(answer) => {
                                self.check_cancelled()?;
                                return Ok(answer);
                            }
                        };
                        set_dataset(&mut query, marker);
                    }
                    self.run_query_scoped(query, Some(dataset), options.substitutions, false)
                });
            }
            return self.run_query_with(query, dataset.as_ref(), options.substitutions, rewrite);
        }
        let run = |q: spargebra::Query| -> Result<Vec<Vec<Option<Term>>>, Error> {
            let QueryResults::Solutions(solutions) = self.run_query(q)? else {
                unreachable!("a SELECT query")
            };
            let variables: Vec<Variable> = solutions.variables().to_vec();
            solutions
                .map(|s| {
                    let s = s?;
                    Ok(variables.iter().map(|v| s.get(v).cloned()).collect())
                })
                .collect()
        };
        let source = self.geometry_source();
        let snapshot = match &self.store {
            Dataset::TripleTrail(s) => Some(s.snapshot()),
            Dataset::Oxigraph(_) => None,
        };
        if let Some(q) = aggregate::parallel(
            &query,
            &run,
            &|| self.is_cancelled(),
            source,
            snapshot.as_ref(),
        )? {
            query = q;
        }
        self.run_query(query)
    }

    /// Rewrites `GRAPH <iri> { … }` of a named virtual graph to its SERVICE.
    fn virtual_graphs(&self, query: &mut spargebra::Query) {
        if self.fx_graphs.is_empty() {
            return;
        }
        let (spargebra::Query::Select { pattern, .. }
        | spargebra::Query::Construct { pattern, .. }
        | spargebra::Query::Describe { pattern, .. }
        | spargebra::Query::Ask { pattern, .. }) = query;
        bind_join::virtual_graphs(pattern, &self.fx_graphs);
    }

    /// Sends the values a remote SERVICE, a Facade-X database source, or a vertex parameter
    /// of the pgr and path services joins on along with it (see [`bind_join::bind_join`]).
    fn bind_join(&self, query: &mut spargebra::Query, options: &QueryOptions) -> Result<(), Error> {
        self.bind_join_on(query, &mut |select, shared| {
            let QueryResults::Solutions(solutions) = self.evaluate(select, options.clone())? else {
                unreachable!("a SELECT query")
            };
            let mut rows = Vec::new();
            for solution in solutions {
                if rows.len() == bind_join::BIND_JOIN_MAX_ROWS {
                    return Ok(None);
                }
                let solution = solution?;
                rows.push(shared.iter().map(|v| solution.get(v).cloned()).collect());
            }
            Ok(Some(rows))
        })
    }

    /// [`Engine::bind_join`] with the pattern around a SERVICE evaluated by `run`, as a
    /// `SELECT DISTINCT` of the variables given: on the data the query is about, which is not
    /// the store's when shapes are validated (#2016).
    fn bind_join_on(
        &self,
        query: &mut spargebra::Query,
        run: &mut bind_join::Select<'_, Error>,
    ) -> Result<(), Error> {
        let fx = self.fx.as_ref().filter(|fx| fx.has_databases());
        // A Facade-X database source, and a compatibility report (#952), take the LIMIT.
        let takes = |iri: &str, inner: &spargebra::algebra::GraphPattern| {
            (iri == PGR_SERVICE && tripletrail_pgr::takes_limit(inner))
                || fx.is_some_and(|fx| fx.takes_limit(iri, inner))
        };
        match query {
            spargebra::Query::Select { pattern, .. }
            | spargebra::Query::Construct { pattern, .. } => {
                bind_join::push_limit(pattern, &takes);
            }
            _ => {}
        }
        #[cfg(feature = "remote-service")]
        let remote = self.remote.as_ref();
        let binds = |iri: &str,
                     inner: &spargebra::algebra::GraphPattern,
                     shared: &[Variable]|
         -> Option<usize> {
            // A routing or path parameter given as a variable of the pattern before (#785):
            // all its values in one call, since one search serves them all.
            // Not for a parameter also given constants: its variable is then a result column,
            // which joins with the pattern as any other.
            if let Some(groups) = bound_parameters(iri) {
                let takes = groups.iter().any(|group| {
                    !tripletrail_pgr::bound::has_constant(inner, group)
                        && tripletrail_pgr::bound::parameter_variables(inner, group)
                            .iter()
                            .any(|v| shared.contains(v))
                });
                return takes.then_some(usize::MAX);
            }
            #[cfg(feature = "remote-service")]
            if remote.is_some_and(|r| r.allows(iri)) {
                return Some(bind_join::BIND_JOIN_BATCH);
            }
            fx?.bind_join_batch(iri, inner, shared)
        };
        let (dataset, pattern, base_iri) = match query {
            spargebra::Query::Select {
                dataset,
                pattern,
                base_iri,
            }
            | spargebra::Query::Construct {
                dataset,
                pattern,
                base_iri,
                ..
            }
            | spargebra::Query::Describe {
                dataset,
                pattern,
                base_iri,
            }
            | spargebra::Query::Ask {
                dataset,
                pattern,
                base_iri,
            } => (dataset.clone(), pattern, base_iri.clone()),
        };
        let mut select = |outer: spargebra::algebra::GraphPattern,
                          shared: &[Variable]|
         -> Result<bind_join::Rows, Error> {
            let query = spargebra::Query::Select {
                dataset: dataset.clone(),
                pattern: spargebra::algebra::GraphPattern::Distinct {
                    inner: Box::new(spargebra::algebra::GraphPattern::Project {
                        inner: Box::new(outer),
                        variables: shared.to_vec(),
                    }),
                },
                base_iri: base_iri.clone(),
            };
            run(query, shared)
        };
        bind_join::bind_join(pattern, &binds, &mut select)
    }

    /// [`Engine::bind_join`] for the `WHERE` of an update's first operation, when it is a
    /// `DELETE`/`INSERT … WHERE`, so that an ETL step can write what it routed from vertices of
    /// the data (#785). Only the first: the pattern before the SERVICE is read before the
    /// update runs, and a later operation must see what the earlier ones wrote.
    fn bind_join_update(&self, update: &mut spargebra::Update) -> Result<(), Error> {
        let Some(spargebra::GraphUpdateOperation::DeleteInsert { using, pattern, .. }) =
            update.operations.first_mut()
        else {
            return Ok(());
        };
        let mut query = spargebra::Query::Select {
            dataset: using.clone(),
            pattern: std::mem::replace(
                &mut **pattern,
                spargebra::algebra::GraphPattern::Bgp {
                    patterns: Vec::new(),
                },
            ),
            base_iri: update.base_iri.clone(),
        };
        let result = match self.on_query_dataset(&query, None) {
            Some(scoped) => scoped.bind_join(&mut query, &QueryOptions::default()),
            None => self.bind_join(&mut query, &QueryOptions::default()),
        };
        let spargebra::Query::Select { pattern: p, .. } = query else {
            unreachable!("a SELECT query")
        };
        **pattern = p;
        result
    }

    /// The spatial rewrite of a query by a caller who may read only `readable` graphs (#203),
    /// evaluated on `dataset` (theirs, narrowed): it reads a view of the index holding only
    /// the geometries of those graphs, and evaluates its own queries on `dataset`. Its other
    /// rewrites (counts from statistics, the range index, nearest neighbours) are left out:
    /// they read the whole store. To be called inside a table scope, with the evaluation.
    fn scoped_spatial_rewrite(
        &self,
        mut query: spargebra::Query,
        readable: &ReadableGraphs,
        dataset: &QueryDataset,
    ) -> Result<spargebra::Query, Error> {
        if !self.spatial_rewrite_on() {
            return Ok(query);
        }
        let own = |q: &mut spargebra::Query| match q {
            spargebra::Query::Select { dataset, .. }
            | spargebra::Query::Construct { dataset, .. }
            | spargebra::Query::Describe { dataset, .. }
            | spargebra::Query::Ask { dataset, .. } => std::mem::take(dataset),
        };
        // The query's own dataset (the marker `evaluate` set) is in `dataset` already: the
        // rewrite sees the query as one on the default graph, which `Scoped` reads as
        // `dataset`.
        let marker = own(&mut query);
        let ctx = Scoped {
            engine: self,
            dataset: Some(dataset),
            index: &|| self.view_index(readable),
            rows: None,
        };
        let (mut rewritten, stats) = rewrite_query(query, &ctx);
        match &mut rewritten {
            spargebra::Query::Select { dataset, .. }
            | spargebra::Query::Construct { dataset, .. }
            | spargebra::Query::Describe { dataset, .. }
            | spargebra::Query::Ask { dataset, .. } => *dataset = marker,
        }
        let over_memory = stats.over_memory;
        *self.spatial.last.lock_unpoisoned() = stats;
        self.check_cancelled()?;
        check_spatial_memory(over_memory)?;
        Ok(rewritten)
    }

    /// Evaluates a parsed query: the nearest-neighbour path, the spatial rewrite, planning.
    fn run_query(&self, query: spargebra::Query) -> Result<QueryResults<'static>, Error> {
        self.run_query_with(query, None, Vec::new(), true)
    }

    fn run_query_with(
        &self,
        query: spargebra::Query,
        dataset: Option<&QueryDataset>,
        substitutions: Vec<(Variable, Term)>,
        rewrite: bool,
    ) -> Result<QueryResults<'static>, Error> {
        // The result tables the rewrite hands to the evaluation live until it has started.
        tripletrail_store::table_scope(|| {
            self.run_query_scoped(query, dataset, substitutions, rewrite)
        })
    }

    /// `query` with its `tt:search` calls (#188) answered from the full-text index. Only on
    /// the tripletrail store. On a `dataset` (a caller's readable graphs, the protocol's), from
    /// an index of its graphs alone (#203).
    fn search_rewrite(
        &self,
        query: spargebra::Query,
        dataset: Option<&QueryDataset>,
    ) -> Result<spargebra::Query, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "tt:search needs the tripletrail store".to_owned(),
            ));
        };
        let source = dataset.map(|d| self.search_source(store, store.snapshot(), Some(d)));
        self.search_rewrite_on(query, store, source, dataset, None)
    }

    /// `update` with the `tt:search` calls of its WHERE clauses answered from the full-text
    /// index (#188), as of the store before the update: a call in an operation after one that
    /// changes data would not see those changes, and is refused. Not yet for a caller limited
    /// to some graphs or rows (`limited`).
    fn search_rewrite_update(
        &self,
        mut update: spargebra::Update,
        limited: bool,
        rewrite: bool,
    ) -> Result<spargebra::Update, Error> {
        use spargebra::GraphUpdateOperation as Op;
        let searches =
            |op: &Op| matches!(op, Op::DeleteInsert { pattern, .. } if text::calls_search(pattern));
        if !update.operations.iter().any(searches) {
            return Ok(update);
        }
        if limited {
            return Err(Error::Request(
                "tt:search and the other full-text searches are not supported in an update \
                 limited by access rules; search in a query first"
                    .to_owned(),
            ));
        }
        let first = update.operations.iter().position(searches).unwrap_or(0);
        if update.operations[..first].iter().any(|op| {
            !matches!(op, Op::DeleteInsert { delete, insert, .. } if delete.is_empty() && insert.is_empty())
        }) {
            return Err(Error::Request(
                "a full-text search in an update must be in its first operation: it reads the \
                 store as it was before the update; send the operations as separate requests"
                    .to_owned(),
            ));
        }
        if update.operations[first + 1..].iter().any(searches) {
            return Err(Error::Request(
                "a full-text search in an update must be in its first operation: it reads the \
                 store as it was before the update; send the operations as separate requests"
                    .to_owned(),
            ));
        }
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "tt:search needs the tripletrail store".to_owned(),
            ));
        };
        if !rewrite {
            return Ok(update);
        }
        let ctx = SearchCtx {
            engine: self,
            store,
            snapshot: OnceLock::new(),
            source: None,
            dataset: None,
            rows: None,
        };
        if let Op::DeleteInsert { using, pattern, .. } = &mut update.operations[first] {
            let p = std::mem::replace(
                pattern.as_mut(),
                spargebra::algebra::GraphPattern::Bgp {
                    patterns: Vec::new(),
                },
            );
            **pattern = text::rewrite_where(p, using.as_ref(), &ctx)?;
        }
        self.check_cancelled()?;
        Ok(update)
    }

    /// [`Self::search_rewrite`] on what `source` shows; `None` for the whole store.
    fn search_rewrite_on(
        &self,
        query: spargebra::Query,
        store: &tripletrail_store::Store,
        source: Option<text::Source>,
        dataset: Option<&QueryDataset>,
        rows: Option<(&Arc<RowFilter>, &tripletrail_store::Snapshot)>,
    ) -> Result<spargebra::Query, Error> {
        let ctx = SearchCtx {
            engine: self,
            store,
            snapshot: OnceLock::new(),
            source,
            dataset,
            rows,
        };
        let rewritten = text::rewrite(query, &ctx)?;
        self.check_cancelled()?;
        Ok(rewritten)
    }

    /// The full-text index of the store's current data: built on the first call, brought up
    /// to date with the changes since on a later one, both on a thread of its own. An engine
    /// that is cancelled while it waits gets [`Error::IndexBuilding`], and the build goes on.
    pub fn text_index(&self) -> Result<Arc<text::TextIndex>, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "tt:search needs the tripletrail store".to_owned(),
            ));
        };
        let cancelled = || self.is_cancelled();
        let cancelled: Option<&dyn Fn() -> bool> = match self.cancellation {
            Some(_) => Some(&cancelled),
            None => None,
        };
        self.text.get(store, &self.text_properties(), cancelled)
    }

    /// What `tt:search` reads for a query on `dataset` (#203): the quads of `snapshot` (a view
    /// of the rows a caller sees, or the whole store) in the dataset's graphs, its default
    /// graph's and its named ones. Every graph for no dataset, or a default graph that is the
    /// union of all.
    fn search_source(
        &self,
        store: &tripletrail_store::Store,
        snapshot: tripletrail_store::Snapshot,
        dataset: Option<&QueryDataset>,
    ) -> text::Source {
        let graphs = dataset.and_then(|d| {
            let default = d.default_graph_graphs()?;
            let mut ids = Vec::new();
            for g in default {
                match g {
                    GraphName::DefaultGraph => ids.push(tripletrail_store::TermId(0)),
                    GraphName::NamedNode(n) => ids.extend(snapshot.term_id(n.as_ref().into())),
                    GraphName::BlankNode(b) => ids.extend(snapshot.term_id(b.as_ref().into())),
                }
            }
            let named = match d.available_named_graphs() {
                Some(named) => named.to_vec(),
                None => store.named_graphs(),
            };
            for g in &named {
                ids.extend(snapshot.term_id(g.as_ref().into()));
            }
            ids.sort_unstable();
            ids.dedup();
            Some(ids)
        });
        text::Source {
            snapshot,
            graphs,
            properties: self.text_properties(),
        }
    }

    /// The full-text index of what `source` shows (#203), with statistics of its own: a
    /// search on it ranks as on a store holding only that. Made on first use and brought up
    /// to date like [`Self::text_index`], for the same graphs and row filter; a few are kept.
    fn text_view(&self, source: &text::Source) -> Result<Arc<text::TextIndex>, Error> {
        const VIEWS_KEPT: usize = 8;
        let key = view_key(source);
        let generation = source.snapshot.generation().unwrap_or_default();
        // The view's slot, made if new; the list's lock is held only to find it.
        let slot = {
            let mut views = self.text_views.lock_unpoisoned();
            match views.iter().position(|(k, _)| *k == key) {
                Some(i) => {
                    // The latest used last, so the least recently used goes first.
                    let view = views.remove(i);
                    let slot = Arc::clone(&view.1);
                    views.push(view);
                    slot
                }
                None => {
                    if views.len() >= VIEWS_KEPT {
                        views.remove(0);
                    }
                    let slot = Arc::default();
                    views.push((key, Arc::clone(&slot)));
                    slot
                }
            }
        };
        // Searches of this view wait for the one that builds or patches it, then share it;
        // searches of other views go on. A waiter whose deadline passes gives up.
        let mut index = loop {
            match slot.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    self.check_cancelled()?;
                    std::thread::sleep(std::time::Duration::from_micros(500));
                }
            }
        };
        if let Some(i) = &*index
            && i.generation == generation
            && *i.properties() == source.properties
        {
            return Ok(Arc::clone(i));
        }
        // The builder stops at the query's deadline (a caller can ask for a new view with
        // each dataset). Taken out while it is patched: in place unless a search still holds
        // it, and gone if the patch fails.
        let stop = || self.check_cancelled();
        let updated = match index.take() {
            Some(mut i) => {
                Arc::make_mut(&mut i).update_from(source, &stop)?;
                self.text_view_work[1].fetch_add(1, Ordering::Relaxed);
                i
            }
            None => {
                let i = Arc::new(text::TextIndex::build_from(source, &stop)?);
                self.text_view_work[0].fetch_add(1, Ordering::Relaxed);
                i
            }
        };
        *index = Some(Arc::clone(&updated));
        Ok(updated)
    }

    /// The vector index of `property` in what `source` shows (`None`: the whole store), for
    /// `tt:nearest` (#236): built on first use, brought up to date after writes, and shared
    /// by the queries of the same view; the latest 16 are kept.
    pub fn vector_index(
        &self,
        source: Option<&text::Source>,
        property: &NamedNode,
    ) -> Result<Arc<vector::VectorIndex>, Error> {
        const KEPT: usize = 16;
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "tt:nearest needs the tripletrail store".to_owned(),
            ));
        };
        let whole;
        let (source, key) = match source {
            Some(s) => (s, view_key(s).max(1)),
            None => {
                whole = text::Source::store(store);
                (&whole, 0)
            }
        };
        let slot = {
            let mut slots = self.vectors.lock_unpoisoned();
            match slots
                .iter()
                .position(|(k, p, _)| *k == key && p == property)
            {
                Some(i) => {
                    let found = slots.remove(i);
                    let slot = Arc::clone(&found.2);
                    slots.push(found);
                    slot
                }
                None => {
                    if slots.len() >= KEPT {
                        slots.remove(0);
                    }
                    let slot = Arc::default();
                    slots.push((key, property.clone(), Arc::clone(&slot)));
                    slot
                }
            }
        };
        let mut index = loop {
            match slot.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    self.check_cancelled()?;
                    std::thread::sleep(std::time::Duration::from_micros(500));
                }
            }
        };
        let generation = source.snapshot.generation().unwrap_or_default();
        let graph_min = self.vector_graph_min.load(Ordering::Relaxed);
        // The graphs of the whole store's vectors are kept beside the routing networks, so
        // a restart reads them; those of a caller's view are built again.
        let file = (key == 0)
            .then(|| self.networks.dir())
            .flatten()
            .map(|dir| {
                dir.join("vectors")
                    .join(format!("{:016x}", fnv64(property.as_str())))
            });
        if let Some(i) = &*index
            && i.generation == generation
        {
            i.set_graph_min(graph_min);
            i.set_graph_file(file);
            return Ok(Arc::clone(i));
        }
        let stop = || self.check_cancelled();
        let updated = match index.take() {
            Some(mut i) => {
                Arc::make_mut(&mut i).update_from(source, &stop)?;
                i
            }
            None => Arc::new(vector::VectorIndex::build_from(source, property, &stop)?),
        };
        updated.set_graph_min(graph_min);
        updated.set_graph_file(file);
        *index = Some(Arc::clone(&updated));
        Ok(updated)
    }

    /// How many full-text indexes of callers' views (#203) this engine has built, and how
    /// many times it brought one up to date after a write.
    #[doc(hidden)]
    pub fn text_view_work(&self) -> (usize, usize) {
        (
            self.text_view_work[0].load(Ordering::Relaxed),
            self.text_view_work[1].load(Ordering::Relaxed),
        )
    }

    /// A row filter (#202) for this engine's store from terms: `resources` hidden as subjects
    /// (and as objects, with `references`), `predicates` hidden everywhere, and `(subject,
    /// predicate)` pairs hidden on that subject only. Terms the store does not hold are left
    /// out, as they hide nothing. Only on the tripletrail store.
    pub fn row_filter(
        &self,
        resources: &[NamedOrBlankNode],
        references: bool,
        predicates: &[NamedNode],
        subject_predicates: &[(NamedOrBlankNode, NamedNode)],
    ) -> Result<RowFilter, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Row-level access rules need the tripletrail store".to_owned(),
            ));
        };
        let id = |t: oxigraph::model::TermRef<'_>| store.term_id(t);
        let mut filter = RowFilter::new();
        for r in resources {
            if let Some(i) = id(r.as_ref().into()) {
                filter.hide_resource(i, references);
            }
        }
        for p in predicates {
            if let Some(i) = id(p.as_ref().into()) {
                filter.hide_predicate(i);
            }
        }
        for (s, p) in subject_predicates {
            if let (Some(s), Some(p)) = (id(s.as_ref().into()), id(p.as_ref().into())) {
                filter.hide_predicate_on(s, p);
            }
        }
        Ok(filter)
    }

    /// A query on a view without the quads `rows` hides (#202): evaluated on that view, so
    /// every scan, and with it every join, `OPTIONAL`, `MINUS`, `EXISTS`, path and
    /// aggregate, sees only what the caller may see.
    /// `query` with the count and id-row shortcuts (#204) a caller limited to some graphs or
    /// rows can take: those `run_query_scoped` takes on the whole store, on a view of what
    /// the caller sees. `rows` is what row rules hide; `dataset` the caller's (their graphs,
    /// the union, or `None` for the default graph). The view hides the quads of other graphs,
    /// the copies of a triple in several of the caller's graphs (each triple once, as their
    /// merge reads it) and the rows: the shortcuts read scans of it, as they read the union
    /// of all graphs. Unchanged for a query with a dataset of its own, and when nothing is
    /// taken. To be called inside a table scope, with the evaluation.
    fn view_shortcuts(
        &self,
        query: spargebra::Query,
        base: &Snapshot,
        rows: Option<&Arc<tripletrail_store::RowFilter>>,
        dataset: Option<&QueryDataset>,
    ) -> Viewed {
        use oxigraph::model::GraphName;
        if has_own_dataset(&query) {
            return Viewed::Query(query);
        }
        // The view below holds the caller's graphs for the default graph only: a `GRAPH`
        // pattern would read the other named graphs of the store through it. The evaluator
        // reads `GRAPH` within the caller's named graphs.
        if dataset.is_some() {
            let (spargebra::Query::Select { pattern, .. }
            | spargebra::Query::Construct { pattern, .. }
            | spargebra::Query::Describe { pattern, .. }
            | spargebra::Query::Ask { pattern, .. }) = &query;
            if graph_use::graph_use(pattern, "").graph {
                return Viewed::Query(query);
            }
        }
        let cancelled = || self.is_cancelled();
        let merge = |hidden: Option<Arc<tripletrail_store::RowFilter>>| match (hidden, rows) {
            (Some(h), Some(r)) => Some(Arc::new(h.merged(r))),
            (h, r) => h.or_else(|| r.cloned()),
        };
        let (filter, graph) = match dataset.map(QueryDataset::default_graph_graphs) {
            None => (rows.cloned(), GraphSelector::Default),
            // Without named graphs the union is the default graph (#924): read as it, with
            // the default graph's value columns.
            Some(None) if !base.has_named_graphs() => (rows.cloned(), GraphSelector::Default),
            Some(None) => {
                let Some(scan) = union_scan(&query, base) else {
                    return Viewed::Query(query);
                };
                let Some(filter) = self.view_filter(base, None, rows, || {
                    match rows.map(|r| r.hidden_graphs()) {
                        Some(hidden) => base.union_copies_without(hidden, scan, &cancelled),
                        None => base.union_copies(scan, &cancelled),
                    }
                    .map(merge)
                }) else {
                    return Viewed::Query(query);
                };
                (filter, GraphSelector::All)
            }
            Some(Some(graphs)) => {
                let mut ids: Vec<tripletrail_store::TermId> = graphs
                    .iter()
                    .filter_map(|g| match g {
                        GraphName::DefaultGraph => Some(tripletrail_store::TermId::DEFAULT_GRAPH),
                        GraphName::NamedNode(n) => base.term_id(n.as_ref().into()),
                        GraphName::BlankNode(b) => base.term_id(b.as_ref().into()),
                    })
                    // A triple is read in a graph that is shown, not in the hidden one that
                    // holds it too.
                    .filter(|id| rows.is_none_or(|r| !r.hidden_graphs().contains(&id.0)))
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                match ids.as_slice() {
                    // One graph: read as it is.
                    [g] if *g == tripletrail_store::TermId::DEFAULT_GRAPH => {
                        (rows.cloned(), GraphSelector::Default)
                    }
                    [g] => (rows.cloned(), GraphSelector::Graph(*g)),
                    _ => {
                        let Some(scan) = union_scan(&query, base) else {
                            return Viewed::Query(query);
                        };
                        let key = ids.iter().map(|g| g.0).collect();
                        let Some(filter) = self.view_filter(base, Some(key), rows, || {
                            base.copies_within(&ids, scan, &cancelled)
                                .map(|within| merge(Some(within)))
                        }) else {
                            return Viewed::Query(query);
                        };
                        (filter, GraphSelector::All)
                    }
                }
            }
        };
        let view = base.clone().with_rows(filter);
        // The value-ordered columns of the default graph's predicates (#297) for a top-k
        // (#924): they hold every value, those of hidden quads too, but the rows are joined
        // from the best values through the view, and more values taken while too few are
        // seen, so the rows it hides are never given. Not for the graphs of a grant.
        let column = |p: &NamedNode, g: Option<&NamedNode>| {
            self.spatial.ranges.column(self, p, g, Some(base))
        };
        let columns: Option<&idtree::Columns> = (graph == GraphSelector::Default
            && dataset.is_none_or(|d| d.default_graph_graphs().is_none()))
        .then_some(&column);
        let (query, counted) = count::rewrite(
            query,
            &view,
            graph,
            &cancelled,
            columns,
            None,
            self.time_offset(),
        );
        // The id executor (#11), as for a caller who sees everything: the whole query from
        // tables of ids read through the view, when they cover it (#889).
        if executor_ids() && !Hints::current().id_rewrites_off {
            let tabled = view.clone().with_pending_tables();
            let tabled = tabled.with_stop(self.cancellation.clone());
            let eval = idtree::Eval {
                snapshot: &tabled,
                cancelled: &cancelled,
                graph,
                columns,
                named: None,
                time_offset: self.time_offset(),
            };
            if let Some(answer) = direct::answer(&query, &eval) {
                self.view_shortcuts
                    .fetch_add(counted as u64 + 1, Ordering::Relaxed);
                return Viewed::Answer(direct::results(Arc::new(answer)));
            }
        }
        let (query, read) = rows::rewrite(query, &view, graph, &cancelled, self.time_offset());
        self.view_shortcuts
            .fetch_add((counted + read) as u64, Ordering::Relaxed);
        Viewed::Query(query)
    }

    /// The filter of a view of [`Engine::view_shortcuts`] showing `graphs` (`None` for all)
    /// under `rows`, as `make` gives it, kept per store version. `None` when `make` gives none.
    fn view_filter(
        &self,
        base: &Snapshot,
        graphs: Option<Vec<u64>>,
        rows: Option<&Arc<tripletrail_store::RowFilter>>,
        make: impl FnOnce() -> Option<Option<Arc<tripletrail_store::RowFilter>>>,
    ) -> Option<Option<Arc<tripletrail_store::RowFilter>>> {
        let Some(generation) = base.generation() else {
            return make();
        };
        let key: ViewKey = (generation, graphs, rows.map_or(0, |r| r.fingerprint()));
        // What decides what a caller sees is never matched by a fingerprint alone.
        let same_rows = |kept: &ViewFilter| match (kept, rows) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || **a == **b,
            _ => false,
        };
        {
            let mut kept = self.view_filters.lock_unpoisoned();
            if let Some(i) = kept.iter().position(|(k, r, _)| *k == key && same_rows(r)) {
                let entry = kept.remove(i);
                let filter = entry.2.clone();
                kept.push(entry);
                return Some(filter);
            }
        }
        let filter = make()?;
        let mut kept = self.view_filters.lock_unpoisoned();
        // Those of older versions are of no more use.
        kept.retain(|(k, _, _)| k.0 >= generation);
        if kept.len() >= VIEW_FILTERS {
            kept.remove(0);
        }
        kept.push((key, rows.cloned(), filter.clone()));
        Some(filter)
    }

    fn run_query_rows(
        &self,
        query: spargebra::Query,
        options: QueryOptions,
        rows: Arc<RowFilter>,
        snapshot: Option<tripletrail_store::Snapshot>,
    ) -> Result<QueryResults<'static>, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Row-level access rules need the tripletrail store".to_owned(),
            ));
        };
        // The built-in services read what the query reads (#202); others, and one inside
        // another, are refused.
        let text = query.to_string();
        if text.contains("SERVICE ") {
            let (spargebra::Query::Select { pattern, .. }
            | spargebra::Query::Construct { pattern, .. }
            | spargebra::Query::Describe { pattern, .. }
            | spargebra::Query::Ask { pattern, .. }) = &query;
            scoped_services_only(pattern, &text, blocked::Limit::Rows)?;
        }
        let union = !has_own_dataset(&query);
        let dataset = options
            .dataset
            .filter(|d| !d.is_default_dataset())
            .or_else(|| self.union_dataset().filter(|_| union));
        tripletrail_store::table_scope(|| {
            let base = snapshot.unwrap_or_else(|| store.snapshot());
            let filtered = base.clone().with_rows(Some(Arc::clone(&rows)));
            // Searched in what the caller sees (#203).
            let query = if text::query_calls_search(&query) {
                let source = self.search_source(store, filtered.clone(), dataset.as_ref());
                self.search_rewrite_on(
                    query,
                    store,
                    Some(source),
                    dataset.as_ref(),
                    Some((&rows, &base)),
                )?
            } else {
                query
            };
            let query = zero_length::rewrite(query, &filtered, dataset.as_ref());
            // Substituted variables are bound already: they are not renamed.
            let query = if options.substitutions.is_empty() {
                equality::rewrite_query(query, &resources(&filtered))
            } else {
                query
            };
            // The spatial rewrite reads a view of the index holding only the geometries the
            // view shows, and evaluates its own queries on the view: what it hands on is
            // visible rows only. Not for a query with its own dataset.
            let query = if !has_own_dataset(&query) && self.spatial_rewrite_on() {
                let ctx = Scoped {
                    engine: self,
                    dataset: dataset.as_ref(),
                    index: &|| self.rows_index(options.readable.as_ref(), &rows, &filtered),
                    rows: Some((&rows, &base)),
                };
                let (rewritten, stats) = rewrite_query(query, &ctx);
                let over_memory = stats.over_memory;
                *self.spatial.last.lock_unpoisoned() = stats;
                self.check_cancelled()?;
                check_spatial_memory(over_memory)?;
                rewritten
            } else {
                query
            };
            // Substituted variables are bound when evaluation starts: the shortcuts would not
            // see them.
            let query = if options.substitutions.is_empty() {
                match self.view_shortcuts(query, &base, Some(&rows), dataset.as_ref()) {
                    Viewed::Query(query) => query,
                    Viewed::Answer(answer) => {
                        self.check_cancelled()?;
                        return Ok(answer);
                    }
                }
            } else {
                query
            };
            let evaluator = if text.contains("SERVICE ") {
                Self {
                    service_rows: Some(tripletrail_store::RowView {
                        rows: Arc::clone(&rows),
                        base: base.clone(),
                    }),
                    service_dataset: self.service_dataset.clone().or_else(|| dataset.clone()),
                    ..self.clone()
                }
                .evaluator()
            } else {
                self.evaluator()
            };
            let mut prepared = evaluator.for_query(plan::plan_query(query));
            if let Some(dataset) = &dataset {
                *prepared.dataset_mut() = dataset.clone();
            }
            for (variable, value) in options.substitutions {
                prepared = prepared.substitute_variable(variable, value);
            }
            Ok(self.store.execute_with_rows(prepared, rows, base)?)
        })
    }

    /// Sets which executor runs queries by default (#11): `true` (the default) for the id
    /// executor, which answers whole queries from tables of term ids when they cover them and
    /// hands the rest to the evaluator, `false` for the evaluator alone. `#pragma tt.executor` overrides it per query.
    pub fn set_default_executor_ids(ids: bool) {
        EXECUTOR_IDS.store(ids, Ordering::Relaxed);
    }

    fn run_query_scoped(
        &self,
        mut query: spargebra::Query,
        dataset: Option<&QueryDataset>,
        substitutions: Vec<(Variable, Term)>,
        rewrite: bool,
    ) -> Result<QueryResults<'static>, Error> {
        if text::query_calls_search(&query) {
            query = self.search_rewrite(query, dataset)?;
        }
        // Substituted variables are bound when evaluation starts. The spatial rewrite keeps
        // every variable it is given, so what it hands on still meets those bindings; the
        // shortcuts that answer a whole query or aggregate from the store do not see them.
        let shortcuts = rewrite && substitutions.is_empty();
        // On a dataset (the union default graph, a caller's readable graphs) from a copy of
        // its vectors only, as `tt:nearest`; not for a query with a dataset of its own.
        if substitutions.is_empty()
            && (rewrite || dataset.is_some())
            && (dataset.is_some() || !has_own_dataset(&query))
            && let Some(order) = cosine_order::cosine_order(&query)
            && let Some(results) = self.most_similar(&query, &order, dataset)?
        {
            return Ok(results);
        }
        // The view the query is evaluated on, taken before the rewrites that read what is
        // derived from it: the range columns must not be newer than it (#328).
        let at = match &self.store {
            Dataset::TripleTrail(store) => {
                Some(query_snapshot(store).with_stop(self.cancellation.clone()))
            }
            Dataset::Oxigraph(_) => None,
        };
        if rewrite && self.spatial_rewrite_on() {
            if dataset.is_none()
                && shortcuts
                && let Some(knn) = tripletrail_spatial::knn(&query)
                && let Some(results) = self.nearest(&query, &knn)?
            {
                return Ok(results);
            }
            let (rewritten, stats) = rewrite_query(query, self);
            query = rewritten;
            if dataset.is_none() && shortcuts {
                query = range::rewrite(query, self, at.as_ref()).0;
            }
            let over_memory = stats.over_memory;
            *self.spatial.last.lock_unpoisoned() = stats;
            self.check_cancelled()?;
            check_spatial_memory(over_memory)?;
        }
        // With the result tables the spatial rewrite registered after the view was taken (the
        // pairs of a spatial join): the count pass reads them as tables, not through the
        // evaluator (#363).
        let at = at.map(Snapshot::with_pending_tables);
        // Joins written as filters (#185), before the count shortcuts read the pattern.
        // Substituted variables are bound already: they are not renamed.
        if shortcuts && let Some(at) = &at {
            query = equality::rewrite_query(query, &resources(at));
        }
        // The view the rewrites read is the one the query is evaluated on: the terms they make
        // up are known only to it (#11).
        let mut base = None;
        if shortcuts && let Some(at) = &at {
            let snapshot = at.clone();
            base = Some(snapshot.clone());
            // The union of all graphs as the default graph: every graph, without the copies
            // of a triple held by several (#808), so each triple is read once.
            let on = match dataset {
                None => Some((snapshot, GraphSelector::Default)),
                Some(d) if d.default_graph_graphs().is_none() => {
                    union_ids(&query, snapshot, &|| self.is_cancelled())
                }
                Some(_) => None,
            };
            if let Some((snapshot, graph)) = on {
                // The value-ordered columns of predicates (#297), for a top-k of the query
                // and of its sub-selects, counted or not (#360): the default graph's, or a
                // named graph's for a top-k inside `GRAPH <g>` (#533). Not for a caller with a
                // dataset (readable graphs): as the range rewrite, the columns are the whole
                // graph's.
                let columns = |p: &NamedNode, g: Option<&NamedNode>| {
                    self.spatial.ranges.column(self, p, g, Some(at))
                };
                let columns: Option<&idtree::Columns> = dataset.is_none().then_some(&columns);
                query = count::rewrite(
                    query,
                    &snapshot,
                    graph,
                    &|| self.is_cancelled(),
                    columns,
                    (graph == GraphSelector::All).then_some(at),
                    self.time_offset(),
                )
                .0;
                // The id executor (#11): the whole query from tables of ids, if they cover it.
                if executor_ids() && !Hints::current().id_rewrites_off {
                    // With the tables the count pass just registered (groups read back, #185).
                    let tabled = snapshot.clone().with_pending_tables();
                    let eval = idtree::Eval {
                        snapshot: &tabled,
                        cancelled: &|| self.is_cancelled(),
                        graph,
                        columns,
                        // GRAPH over the union reads the graphs as they are (#437).
                        named: (graph == GraphSelector::All).then_some(at),
                        time_offset: self.time_offset(),
                    };
                    if let Some(answer) = direct::answer(&query, &eval) {
                        self.check_cancelled()?;
                        return Ok(direct::results(Arc::new(answer)));
                    }
                    if let Some(triples) = direct::construct(&query, &eval) {
                        self.check_cancelled()?;
                        return Ok(triples);
                    }
                }
                query = rows::rewrite(
                    query,
                    &snapshot,
                    graph,
                    &|| self.is_cancelled(),
                    self.time_offset(),
                )
                .0;
                if graph == GraphSelector::Default {
                    measures::warm(&query, &snapshot, &|| self.is_cancelled());
                }
            }
        }
        if let Some(at) = at {
            let snapshot = base.get_or_insert(at);
            query = zero_length::rewrite(query, snapshot, dataset);
        }
        let mut prepared = self.evaluator().for_query(plan::plan_query(query));
        if let Some(dataset) = dataset {
            *prepared.dataset_mut() = dataset.clone();
        }
        for (variable, value) in substitutions {
            prepared = prepared.substitute_variable(variable, value);
        }
        Ok(self.store.execute_on(prepared, base)?)
    }

    /// Evaluates a query to the end and returns how it was evaluated: Oxigraph's plan with
    /// row counts and timings per operator, and what the spatial rewrite did, as JSON.
    pub fn explain(&self, query: &str) -> Result<String, Error> {
        let hints = Hints::parse(query).map_err(Error::Request)?;
        self.scope(hints, || {
            tripletrail_store::table_scope(|| self.explain_scoped(query))
        })
    }

    /// [`Self::explain`] for a caller who may read only `readable` graphs (#203): the query is
    /// evaluated on its dataset narrowed to them, as [`QueryOptions::readable`] does, and only
    /// its row count is given (`{"rows":N,"restricted":true}`). The plan and the spatial
    /// rewrite's counters are left out: they are chosen from what the whole store holds, so
    /// they would tell whether other graphs hold a guessed triple.
    pub fn explain_readable(
        &self,
        query: &str,
        readable: &ReadableGraphs,
    ) -> Result<String, Error> {
        let hints = Hints::parse(query).map_err(Error::Request)?;
        self.scope(hints, || {
            tripletrail_store::table_scope(|| self.explain_scoped_in(query, Some(readable)))
        })
    }

    /// The triple patterns of a query's `WHERE` (#202, the access explain page), each as a
    /// `WHERE` body of its own, inside its `GRAPH` when it has one. Property paths and the
    /// patterns of `EXISTS` filters are left out.
    pub fn query_patterns(query: &str) -> Result<Vec<String>, Error> {
        use spargebra::algebra::GraphPattern as P;
        fn walk(p: &P, graph: Option<&str>, out: &mut Vec<String>) {
            match p {
                P::Bgp { patterns } => {
                    for t in patterns {
                        let text = match graph {
                            Some(g) => format!("GRAPH {g} {{ {t} }}"),
                            None => format!("{t}"),
                        };
                        if !out.contains(&text) {
                            out.push(text);
                        }
                    }
                }
                P::Join { left, right }
                | P::LeftJoin { left, right, .. }
                | P::Lateral { left, right }
                | P::Union { left, right }
                | P::Minus { left, right } => {
                    walk(left, graph, out);
                    walk(right, graph, out);
                }
                P::Graph { name, inner } => walk(inner, Some(&name.to_string()), out),
                P::Filter { inner, .. }
                | P::Extend { inner, .. }
                | P::OrderBy { inner, .. }
                | P::Project { inner, .. }
                | P::Distinct { inner }
                | P::Reduced { inner }
                | P::Slice { inner, .. }
                | P::Group { inner, .. } => walk(inner, graph, out),
                P::Path { .. } | P::Values { .. } | P::Service { .. } => {}
            }
        }
        let query = spargebra::SparqlParser::new()
            .parse_query(query)
            .map_err(|e| Error::Request(e.to_string()))?;
        let pattern = match &query {
            spargebra::Query::Select { pattern, .. }
            | spargebra::Query::Construct { pattern, .. }
            | spargebra::Query::Describe { pattern, .. }
            | spargebra::Query::Ask { pattern, .. } => pattern,
        };
        let mut out = Vec::new();
        walk(pattern, None, &mut out);
        Ok(out)
    }

    /// [`Self::explain`] for a caller under row rules (#202), with `options` as the query
    /// would get them (`row_rules`, `readable`): the query is evaluated as such a query is,
    /// and only its row count is given (`{"rows":N,"restricted":true}`), as
    /// [`Self::explain_readable`] gives it, for the same reason.
    pub fn explain_restricted(&self, query: &str, options: QueryOptions) -> Result<String, Error> {
        let rows = match self.query_with_options(query, options)? {
            QueryResults::Solutions(s) => s
                .map(|r| r.map(|_| ()))
                .collect::<Result<Vec<_>, _>>()?
                .len(),
            QueryResults::Graph(t) => t
                .map(|r| r.map(|_| ()))
                .collect::<Result<Vec<_>, _>>()?
                .len(),
            QueryResults::Boolean(_) => 1,
        };
        Ok(format!(r#"{{"rows":{rows},"restricted":true}}"#))
    }

    fn explain_scoped(&self, query: &str) -> Result<String, Error> {
        self.explain_scoped_in(query, None)
    }

    fn explain_scoped_in(
        &self,
        query: &str,
        readable: Option<&ReadableGraphs>,
    ) -> Result<String, Error> {
        let text = query;
        let mut query = self.with_validity(|| Self::parse_query(query))?;
        if readable.is_none()
            && let Some(scoped) = self.on_query_dataset(&query, None)
        {
            return scoped.explain_scoped_in(text, None);
        }
        if self.inline_functions(&mut query) && readable.is_some() {
            return Err(Error::Forbidden(FUNCTIONS_REFUSED.to_owned()));
        }
        if readable.is_none() {
            self.virtual_graphs(&mut query);
        }
        // Database calls are shown as they are made, batched as a query would batch them.
        let (bound, mut calls) = tripletrail_fx::record_database_calls(|| match readable {
            Some(_) => Ok(()),
            None => self.bind_join(&mut query, &QueryOptions::default()),
        });
        bound?;
        let mut stats = RewriteStats::default();
        let mut ranges = Vec::new();
        // Asked once: a named graph committed while the query is prepared must not make its
        // rewrites read the default graph and its evaluation the union (#808).
        let reads_union = self.reads_named_graphs_as_default();
        // As run_query_scoped: the view taken before the rewrites (#328).
        let at = match &self.store {
            Dataset::TripleTrail(store) => {
                Some(query_snapshot(store).with_stop(self.cancellation.clone()))
            }
            Dataset::Oxigraph(_) => None,
        };
        let narrowed = match readable {
            // Explain counts rows without the services' scope: no SERVICE at all here.
            Some(_) if query.to_string().contains("SERVICE ") => {
                return Err(blocked::Limit::Graphs
                    .refusal(&query.to_string(), "with access to only some graphs"));
            }
            Some(r) => Some(r.narrow(&query, None)?),
            None => None,
        };
        // As evaluate: a query naming the stored default graph (#706) goes to the evaluator.
        let plain = names_stored_default_graph(&query, narrowed.as_ref());
        if !plain && readable.is_none() {
            one_graph::rewrite(&mut query, None);
        }
        if !plain && let (Some(readable), Some(dataset)) = (readable, &narrowed) {
            query = self.scoped_spatial_rewrite(query, readable, dataset)?;
            stats = self.last_spatial_stats();
            stats.decisions.clear();
        } else if self.spatial_rewrite_on() && !plain {
            let (rewritten, s) = rewrite_query(query, self);
            stats = s;
            if reads_union && !has_own_dataset(&rewritten) {
                query = rewritten;
            } else {
                (query, ranges) = range::rewrite(rewritten, self, at.as_ref());
            }
        }
        // As run_query_scoped: with the tables the spatial rewrite registered (#363).
        let at = at.map(Snapshot::with_pending_tables);
        // While the ids executor is on: whether it answers the query or hands it on.
        let mut executor = None;
        let union = !has_own_dataset(&query);
        if let Some(at) = &at {
            query = equality::rewrite_query(query, &resources(at));
        }
        // As run_query_scoped: evaluated on the view the rewrites read.
        let mut base = None;
        if narrowed.is_none()
            && !plain
            && let Some(at) = &at
        {
            let snapshot = at.clone();
            base = Some(snapshot.clone());
            // As run_query_scoped: the union reads every graph without the copies (#808).
            let on = if union && reads_union {
                union_ids(&query, snapshot, &|| self.is_cancelled())
            } else {
                Some((snapshot, GraphSelector::Default))
            };
            if let Some((snapshot, graph)) = on {
                let columns = |p: &NamedNode, g: Option<&NamedNode>| {
                    self.spatial.ranges.column(self, p, g, Some(at))
                };
                let columns: Option<&idtree::Columns> = Some(&columns);
                query = count::rewrite(
                    query,
                    &snapshot,
                    graph,
                    &|| self.is_cancelled(),
                    columns,
                    (graph == GraphSelector::All).then_some(at),
                    self.time_offset(),
                )
                .0;
                // Which executor answers it (#11), as run_query_scoped decides.
                if executor_ids() && !Hints::current().id_rewrites_off {
                    let tabled = snapshot.clone().with_pending_tables();
                    let eval = idtree::Eval {
                        snapshot: &tabled,
                        cancelled: &|| self.is_cancelled(),
                        graph,
                        columns,
                        // GRAPH over the union reads the graphs as they are (#437).
                        named: (graph == GraphSelector::All).then_some(at),
                        time_offset: self.time_offset(),
                    };
                    executor = Some(
                        if direct::answer(&query, &eval).is_some()
                            || direct::construct(&query, &eval).is_some()
                        {
                            "ids"
                        } else {
                            "spareval"
                        },
                    );
                }
                query = rows::rewrite(
                    query,
                    &snapshot,
                    graph,
                    &|| self.is_cancelled(),
                    self.time_offset(),
                )
                .0;
            }
        }
        let dataset = match &narrowed {
            Some(d) => Some(d.clone()),
            None => (union && reads_union).then(union_dataset),
        };
        if let Some(at) = at {
            let snapshot = base.get_or_insert(at);
            query = zero_length::rewrite(query, snapshot, dataset.as_ref());
        }
        let mut prepared = self.evaluator().for_query(plan::plan_query(query));
        if let Some(d) = dataset {
            *prepared.dataset_mut() = d;
        }
        let (result, evaluated) = tripletrail_fx::record_database_calls(|| -> Result<_, Error> {
            let (results, explanation) = self.store.explain(prepared, base);
            let rows = match results? {
                QueryResults::Solutions(s) => s
                    .map(|r| r.map(|_| ()))
                    .collect::<Result<Vec<_>, _>>()?
                    .len(),
                QueryResults::Graph(t) => t
                    .map(|r| r.map(|_| ()))
                    .collect::<Result<Vec<_>, _>>()?
                    .len(),
                QueryResults::Boolean(_) => 1,
            };
            Ok((explanation, rows))
        });
        let (explanation, rows) = result?;
        calls.extend(evaluated);
        if narrowed.is_some() {
            // The plan and the rewrite's counters depend on what the whole store holds (the
            // planner's statistics, the properties some graph asserts): shown to a caller who
            // may read only some graphs, they would tell whether hidden graphs hold a guessed
            // triple. Such a caller gets the row count alone.
            return Ok(format!(r#"{{"rows":{rows},"restricted":true}}"#));
        }
        let mut plan = Vec::new();
        explanation
            .write_in_json(&mut plan)
            .map_err(oxigraph::store::StorageError::Io)?;
        let decisions: Vec<String> = stats
            .decisions
            .iter()
            .map(|d| d.to_string())
            .chain(ranges)
            .map(|d| json_string(&d))
            .collect();
        let databases = if calls.is_empty() {
            String::new()
        } else {
            let calls: Vec<String> = calls
                .iter()
                .map(|c| {
                    let params: Vec<String> = c.params.iter().map(|p| json_string(p)).collect();
                    format!(
                        r#"{{"connection":{},"sql":{},"params":[{}],"rows":{},"ms":{:.3}}}"#,
                        c.connection.as_deref().map_or("null".into(), json_string),
                        json_string(&c.sql),
                        params.join(","),
                        c.rows,
                        c.millis
                    )
                })
                .collect();
            format!(r#","databases":[{}]"#, calls.join(","))
        };
        // The query hints in force (#238), as `#pragma` lines.
        let active = Hints::current();
        let hints = if active.is_empty() {
            String::new()
        } else {
            let lines: Vec<String> = active
                .to_string()
                .lines()
                .map(|l| json_string(&format!("#pragma {l}")))
                .collect();
            format!(r#","hints":[{}]"#, lines.join(","))
        };
        let executor = executor.map_or(String::new(), |e| format!(r#","executor":"{e}""#));
        Ok(format!(
            r#"{{"rows":{rows}{databases}{hints}{executor},"spatial":{{"filters":{},"joins":{},"triples":{},"virtual_properties":{},"candidates":{},"skipped":{},"values_over_memory":{},"id_blocks":{},"sides_evaluated":{},"sweeps":{},"pinned":{},"materialized":{},"lookup_ms":{},"decisions":[{}]}},"plan":{}}}"#,
            stats.filters,
            stats.joins,
            stats.triples,
            stats.virtual_properties,
            stats.candidates,
            stats.skipped,
            stats.values_over_memory,
            stats.id_blocks,
            stats.sides_evaluated,
            stats.sweeps,
            stats.pinned,
            stats.materialized,
            stats.lookup.as_secs_f64() * 1000.0,
            decisions.join(","),
            String::from_utf8_lossy(&plan)
        ))
    }

    /// Answers `ORDER BY distance LIMIT k` through the index: evaluates the query restricted
    /// to the geometries within `r` for growing `r` until it returns `k` rows (see
    /// [`tripletrail_spatial::Knn`]). `None` if the index cannot answer it.
    fn nearest(
        &self,
        query: &spargebra::Query,
        knn: &tripletrail_spatial::Knn,
    ) -> Result<Option<QueryResults<'static>>, Error> {
        // Metres or CRS units, depending on the distance function. The first radius takes in a
        // few times `limit` indexed geometries; each round grows it by the shortfall, until it
        // takes in every geometry, or for 16 rounds, after which the full query is used.
        let mut radius = knn.first_radius(self).unwrap_or(10.0);
        let mut total = RewriteStats::default();
        for _ in 0..16 {
            let Some(bounded) = knn.bounded(query, radius, self) else {
                return Ok(None);
            };
            total.filters += 1;
            total.candidates = bounded.stats.candidates;
            total.lookup += bounded.stats.lookup;
            total.other_crs = bounded.stats.other_crs;
            let QueryResults::Solutions(solutions) = self
                .store
                .execute(self.evaluator().for_query(plan::plan_query(bounded.query)))?
            else {
                return Ok(None);
            };
            let variables: Arc<[Variable]> = solutions.variables().into();
            let rows = solutions.collect::<Result<Vec<_>, _>>()?;
            if rows.len() >= knn.limit() || bounded.complete {
                if total.other_crs > 0 {
                    tripletrail_geo::messages::warning(format_args!(
                        "tripletrail-spatial: nearest geometries: left out {} in another CRS than the query's, whose distance to it is an error (#520)",
                        total.other_crs
                    ));
                }
                *self.spatial.last.lock_unpoisoned() = total;
                return Ok(Some(QueryResults::Solutions(QuerySolutionIter::new(
                    variables,
                    rows.into_iter().map(Ok),
                ))));
            }
            radius = knn.next_radius(radius, rows.len());
        }
        Ok(None)
    }

    /// Answers `ORDER BY DESC(tt:cosine(?v, vector)) LIMIT k` through the vector index (#236):
    /// evaluates the query with `?v` restricted to the `n` vectors most similar, and to the
    /// rows whose cosine is above what the vectors left out can reach, until it returns `k`
    /// rows (see [`cosine_order`]). Two rounds at most, from one comparison of the vectors:
    /// the second as large as the first says it takes, up to sixteen times the first and a
    /// quarter of the vectors; past that, or when the first keeps no rows, the query is
    /// evaluated as written, as is one whose `OFFSET` and `LIMIT` add up to more than a sixteenth of the vectors.
    /// `None` if the index does not answer it.
    fn most_similar(
        &self,
        query: &spargebra::Query,
        order: &cosine_order::CosineOrder,
        dataset: Option<&QueryDataset>,
    ) -> Result<Option<QueryResults<'static>>, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Ok(None);
        };
        let source = dataset.map(|d| self.search_source(store, store.snapshot(), Some(d)));
        let index = self.vector_index(source.as_ref(), &order.property)?;
        // A plain string in the form of a vector has a cosine too, but no place in the index.
        if order.limit == 0 || index.strings() > 0 {
            return Ok(None);
        }
        let dim = order.vector.len();
        let all = index.len_of(dim);
        // The rows the `ORDER BY` must give: those skipped by the `OFFSET` too.
        let need = order.offset.saturating_add(order.limit);
        if all == 0 || need.saturating_mul(16) > all {
            return Ok(None);
        }
        let first = (4 * need).max(64).min(all);
        let most = (first * 16).min(all / 4).max(first);
        let error = vector::VectorIndex::exact_error(dim);
        let hits = index.exact(&order.vector, most);
        let mut n = first;
        for round in 0..2 {
            self.check_cancelled()?;
            let kept = &hits[..n.min(hits.len())];
            let complete = kept.len() >= all;
            // A vector left out scores at most the last one kept, so its cosine is at most
            // that plus the error: the rows above it are the first of the whole query.
            let above = match kept.last() {
                Some(last) if !complete => Some(last.score + error),
                _ => None,
            };
            let mut literals: Vec<_> = kept.iter().map(|h| h.literal).collect();
            literals.sort_unstable();
            literals.dedup();
            if literals.is_empty() {
                return Ok(None);
            }
            let Some(table) = SpatialContext::table(
                self,
                std::slice::from_ref(&order.var),
                tripletrail_store::IdRows {
                    width: 1,
                    ids: literals,
                },
            ) else {
                return Ok(None);
            };
            let mut prepared = self
                .evaluator()
                .for_query(plan::plan_query(order.restricted(query, table, above)));
            if let Some(dataset) = dataset {
                *prepared.dataset_mut() = dataset.clone();
            }
            let QueryResults::Solutions(solutions) = self.store.execute(prepared)? else {
                return Ok(None);
            };
            let variables: Arc<[Variable]> = solutions.variables().into();
            let rows = solutions.collect::<Result<Vec<_>, _>>()?;
            if rows.len() >= order.limit {
                self.cosine_orders.fetch_add(1, Ordering::Relaxed);
                return Ok(Some(QueryResults::Solutions(QuerySolutionIter::new(
                    variables,
                    rows.into_iter().map(Ok),
                ))));
            }
            // Past every vector, the rows without a cosine come next: the query as written.
            if complete || round == 1 || rows.is_empty() {
                return Ok(None);
            }
            // As many vectors again as the rows kept so far say it takes, twice over: when
            // that is more than the most compared, the query keeps too few of its rows for
            // the index to help.
            let want = n.saturating_mul(need).saturating_mul(2) / (rows.len() + order.offset);
            if want > most {
                return Ok(None);
            }
            n = want.max(n + 1);
        }
        Ok(None)
    }

    /// An error if the cancellation token was cancelled while the query was planned: the
    /// deadline covers planning (the spatial rewrite's side evaluation and pairing) as well
    /// as evaluation.
    fn check_cancelled(&self) -> Result<(), Error> {
        if self.is_cancelled() {
            return Err(oxigraph::sparql::QueryEvaluationError::Cancelled.into());
        }
        Ok(())
    }

    /// Runs work outside the query engine, such as reading a body, within this engine's limits:
    /// [`tripletrail_geo::cancel::stopped`] says so in `f` once the engine's cancellation token
    /// fires, or once `f` holds more than the query memory. What a stopped `f` made is dropped.
    pub fn within_limits<T>(&self, f: impl FnOnce() -> T) -> Result<T, Error> {
        use oxigraph::sparql::QueryEvaluationError;
        use tripletrail_pgr::held::{Ended, within_limits};
        within_limits(self.cancellation.as_ref(), f).map_err(|ended| {
            Error::Query(match ended {
                Ended::Cancelled => QueryEvaluationError::Cancelled,
                Ended::Memory(limit) => QueryEvaluationError::MemoryLimit(limit),
            })
        })
    }

    /// Whether the cancellation token of this engine (a deadline, a client gone) has fired.
    pub fn is_cancelled(&self) -> bool {
        self.cancellation
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
    }

    /// Runs a SPARQL update. Spatial FILTERs in the `WHERE` of its first `DELETE`/`INSERT`
    /// operation use the spatial index, as in [`Engine::query`].
    pub fn update(&self, update: &str) -> Result<(), Error> {
        self.update_with_options(update, &UpdateOptions::default())
    }

    /// [`Engine::update`] with a base IRI and the SPARQL Protocol's `USING` dataset.
    pub fn update_with_options(&self, update: &str, options: &UpdateOptions) -> Result<(), Error> {
        self.update_counted(update, options).map(|_| ())
    }

    /// [`Engine::update_with_options`], saying what the update changed (#1521): `None` on a
    /// store that does not tell (Oxigraph's).
    pub fn update_counted(
        &self,
        update: &str,
        options: &UpdateOptions,
    ) -> Result<Option<UpdateCounts>, Error> {
        let hints = Hints::parse(update).map_err(Error::Request)?;
        self.scope(hints, || {
            let update = self.with_validity(|| {
                Self::parse_update_with_base(update, options.base_iri.as_deref())
            })?;
            self.update_parsed(update, options)
        })
    }

    /// Runs several updates as one: all of them or none. Each is a text with the values of its
    /// own variables, bound as [`UpdateOptions::substitutions`], which are left empty here.
    pub fn update_all(
        &self,
        updates: &[(String, Vec<(Variable, Term)>)],
        options: &UpdateOptions,
    ) -> Result<Option<UpdateCounts>, Error> {
        let texts: Vec<&str> = updates.iter().map(|(text, _)| text.as_str()).collect();
        let hints = Hints::parse(&texts.join("\n")).map_err(Error::Request)?;
        self.scope(hints, || {
            let update = self.with_validity(|| {
                let mut all = spargebra::Update {
                    base_iri: None,
                    operations: Vec::new(),
                };
                for (text, substitutions) in updates {
                    let mut update =
                        Self::parse_update_with_base(text, options.base_iri.as_deref())?;
                    if !substitutions.is_empty() {
                        bindings::bind_update(
                            &mut update,
                            substitutions,
                            options.substitute_in_sub_selects,
                        )?;
                    }
                    all.base_iri = update.base_iri.or(all.base_iri);
                    all.operations.append(&mut update.operations);
                }
                Ok::<_, Error>(all)
            })?;
            self.update_parsed(update, options)
        })
    }

    fn update_parsed(
        &self,
        mut update: spargebra::Update,
        options: &UpdateOptions,
    ) -> Result<Option<UpdateCounts>, Error> {
        refuse_load(&update)?;
        if let Some((default, named)) = &options.using {
            for operation in &mut update.operations {
                if let spargebra::GraphUpdateOperation::DeleteInsert { using, .. } = operation {
                    if using.is_some() {
                        return Err(Error::Request(
                            "The update has USING or WITH of its own, and the request gives \
                             using-graph-uri or using-named-graph-uri"
                                .into(),
                        ));
                    }
                    *using = Some(spargebra::algebra::QueryDataset {
                        default: default.clone(),
                        named: Some(named.clone()),
                    });
                }
            }
        }
        // The caller's values in place of their variables (#1522), before the access
        // checks and rewrites see the update.
        if !options.substitutions.is_empty() {
            bindings::bind_update(
                &mut update,
                &options.substitutions,
                options.substitute_in_sub_selects,
            )?;
        }
        // A misspelt TripleTrail property function in a WHERE matched nothing, so the update
        // wrote nothing; it is refused as in a query (#723).
        misspelt::check_update(
            &update,
            &|iri| self.udf.iter().any(|f| f.iri.as_str() == iri),
            &|iri| self.has_predicate(iri),
        )
        .map_err(Error::Request)?;
        let limited =
            options.readable.is_some() || options.writable.is_some() || options.deletable.is_some();
        if self.udf.inline_update(&mut update) && (limited || options.row_rules.is_some()) {
            return Err(Error::Forbidden(FUNCTIONS_REFUSED.to_owned()));
        }
        let services = if limited {
            limit_update(
                &mut update,
                options.readable.as_ref(),
                options.writable.as_ref(),
                options.deletable.as_ref(),
            )?
        } else {
            None
        };
        copy_reads_before_drop(&mut update, self.union_default_graph());
        if !limited && options.row_rules.is_none() {
            self.bind_join_update(&mut update)?;
        }
        // Checked here, rewritten in the table scope that runs the update.
        let update =
            self.search_rewrite_update(update, limited || options.row_rules.is_some(), false)?;
        if let Some(rules) = &options.row_rules {
            return self.update_rows(update, rules);
        }
        // The scoped services read the graphs of the WHERE (#203).
        if let Some(dataset) = services {
            let scoped = Self {
                service_dataset: Some(dataset),
                service_limited: true,
                ..self.clone()
            };
            return tripletrail_store::table_scope(|| scoped.update_scoped(update, false));
        }
        // The result tables the rewrite hands to the evaluation live until it ends.
        tripletrail_store::table_scope(|| self.update_scoped(update, !limited))
    }

    /// An update under row rules (#202), in one transaction of the tripletrail store.
    fn update_rows(
        &self,
        update: spargebra::Update,
        rules: &RowRules,
    ) -> Result<Option<UpdateCounts>, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Row-level access rules need the tripletrail store".to_owned(),
            ));
        };
        // A service's sub-select would read the store past the row filter, as for queries.
        if update.to_string().contains("SERVICE ") {
            return Err(
                blocked::Limit::Rows.refusal(&update.to_string(), "under row-level access rules")
            );
        }
        for op in &update.operations {
            if !matches!(
                op,
                spargebra::GraphUpdateOperation::InsertData { .. }
                    | spargebra::GraphUpdateOperation::DeleteData { .. }
                    | spargebra::GraphUpdateOperation::DeleteInsert { .. }
            ) {
                return Err(Error::Forbidden(
                    "Row-level rules limit what you see of this dataset: only INSERT DATA, \
                     DELETE DATA and DELETE/INSERT … WHERE are taken from you"
                        .to_owned(),
                ));
            }
        }
        let update = plan::plan_update(update);
        self.write_rows(store, rules, |t, before| {
            store.apply_update(
                t,
                &update,
                |_| self.evaluator(),
                self.union_default_graph(),
                before,
            )
        })
        .map(Some)
    }

    /// Changes a graph under row rules (#202), as the Graph Store Protocol does: the quads of
    /// `clear` (a graph) that the caller sees are removed, then `add` added, in one
    /// transaction, with the checks of updates under row rules (adding what the rules hide
    /// is refused, as is leaving a touched resource hidden; hidden quads stay).
    pub fn write_graph_rows(
        &self,
        rules: &RowRules,
        clear: Option<oxigraph::model::GraphName>,
        add: Vec<oxigraph::model::Quad>,
    ) -> Result<(), Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Row-level access rules need the tripletrail store".to_owned(),
            ));
        };
        self.write_rows(store, rules, |t, _| {
            if let Some(graph) = &clear {
                let quads: Vec<_> = t
                    .view()
                    .quads_for_pattern(None, None, None, Some(graph.as_ref()))
                    .collect();
                t.remove_all(&quads);
            }
            t.insert_all(add);
            Ok(())
        })
        .map(|_| ())
    }

    /// A write of the tripletrail store under row rules, in one transaction (see
    /// [`tripletrail_store::RowGuard`]).
    fn write_rows(
        &self,
        store: &tripletrail_store::Store,
        rules: &RowRules,
        write: impl FnOnce(
            &mut tripletrail_store::Transaction<'_>,
            Option<&Arc<tripletrail_store::RowFilter>>,
        ) -> Result<(), tripletrail_store::UpdateError>,
    ) -> Result<UpdateCounts, Error> {
        let text = |e: Error| e.to_string();
        // Judged on the data before the write: the store's, since the transaction holds the
        // writer (the filter of that generation is shared with queries).
        let before = || self.row_filter_for(&store.snapshot(), rules).map_err(text);
        // Judged for the resources the write changes only (#700), not the whole store.
        let after = |view: &tripletrail_store::Snapshot, resources: &[u64]| {
            row_rules::judge(view, rules, resources, &|| self.is_cancelled()).map_err(text)
        };
        let editable = |view: &tripletrail_store::Snapshot, resources: &[u64]| {
            row_rules::judge_editable(view, rules, resources, &|| self.is_cancelled())
                .map(Option::unwrap_or_default)
                .map_err(text)
        };
        let has_editable = rules
            .rules
            .iter()
            .any(|r| matches!(r, row_rules::RowRule::EditableIf { .. }));
        let guard = tripletrail_store::RowGuard {
            before: &before,
            after: &after,
            editable: has_editable.then_some(&editable as &tripletrail_store::RowsOn<'_>),
        };
        let mut _reading = None;
        let write = |t: &mut tripletrail_store::Transaction<'_>,
                     filter: Option<&Arc<tripletrail_store::RowFilter>>| {
            _reading = self.reading();
            write(t, filter)
        };
        let _limit = self.limit_check();
        let result = tripletrail_store::table_scope(|| store.write_guarded(Some(guard), write));
        match result {
            Ok(changes) => {
                self.refresh_changes(&changes);
                // The writer reads its write: the filter of its rules is ready for the new
                // generation when the write returns (other callers' are computed in the
                // background meanwhile, enterprise #110). A failure here is the next read's.
                let _ = self.row_filter_for(&store.snapshot(), rules);
                Ok(UpdateCounts::of(&changes))
            }
            Err(tripletrail_store::UpdateError::Forbidden(m)) => Err(Error::Forbidden(m)),
            Err(e) => {
                self.invalidate();
                Err(DatasetError::from(e).into())
            }
        }
    }

    fn update_scoped(
        &self,
        mut update: spargebra::Update,
        rewrite: bool,
    ) -> Result<Option<UpdateCounts>, Error> {
        let calls = if self.service_dataset.is_some() {
            Vec::new()
        } else {
            service_datasets(&update)
        };
        if let (Dataset::Oxigraph(_), Some(first)) = (&self.store, calls.first()) {
            // That store runs all the operations with one evaluator.
            if calls.iter().any(|d| d != first) {
                return Err(Error::Request(
                    "On Oxigraph's store, the operations of an update that call a SERVICE must \
                     read the same graphs (USING, WITH)"
                        .to_owned(),
                ));
            }
            if let Some(d) = first {
                return self
                    .with_service_dataset(d.clone().into())
                    .update_scoped(update, rewrite);
            }
        }
        let _reading = self.reading();
        update = self.search_rewrite_update(update, false, true)?;
        if rewrite && self.spatial_rewrite_on() {
            let (rewritten, stats) = tripletrail_spatial::rewrite_update(update, self);
            let over_memory = stats.over_memory;
            *self.spatial.last.lock_unpoisoned() = stats;
            update = rewritten;
            self.check_cancelled()?;
            check_spatial_memory(over_memory)?;
        }
        // Joins written as filters (#185), from what the store held before the update and
        // only for predicates no operation of it may write.
        let written = equality::written_predicates(&update);
        // Taken when a WHERE asks, inside the transaction: an update that waits for its turn
        // would keep the store as it was when it came, a copy of its recent changes for every
        // commit meanwhile (#1591). No commit comes between the operations.
        let snapshot = std::cell::OnceCell::new();
        let resource = |p: &NamedNode| -> bool {
            let Dataset::TripleTrail(store) = &self.store else {
                return false;
            };
            written.as_ref().is_some_and(|w| !w.contains(p))
                && resources(snapshot.get_or_init(|| store.snapshot()))(p)
        };
        // BINDs computed on every core (#292).
        let prepare = |pattern: spargebra::algebra::GraphPattern,
                       needed: &[Variable],
                       run: &tripletrail_store::RunWhere<'_>|
         -> Result<
            spargebra::algebra::GraphPattern,
            tripletrail_store::UpdateError,
        > {
            let pattern = equality::rewrite(pattern, &resource);
            Ok(bind::rewrite(pattern, Some(needed), run)?.0)
        };
        let _limit = self.limit_check();
        let result = self.store.update_with(
            plan::plan_update(update),
            // The services read the graphs of the operation that calls them (#2033).
            |using| match using {
                Some(d) if calls.iter().flatten().any(|c| c == d) => {
                    self.with_service_dataset(d.clone().into()).evaluator()
                }
                _ => self.evaluator(),
            },
            self.union_default_graph(),
            rewrite.then_some(&prepare as &tripletrail_store::PrepareWhere<'_>),
        );
        match &result {
            Ok(Some(changes)) => self.refresh_changes(changes),
            _ => self.invalidate(),
        }
        Ok(result?.as_ref().map(UpdateCounts::of))
    }

    /// [`Engine::refresh`] after a transaction of the tripletrail store. Its changes are net (a
    /// quad removed and inserted again by the same update is not among them), as term ids
    /// decoded here for the range columns, if there are any, without holding all the quads
    /// (#382). The spatial index takes the objects that can touch it (#292), geometry literals
    /// and those of `geo:asWKT`, as ids (#1595).
    fn refresh_changes(&self, changes: &tripletrail_store::Changes) {
        count_changes(changes);
        let predicates = changes.predicates();
        let geometries = changes.objects_where(|p, o| {
            p.as_ref() == AS_WKT || o.kind() == tripletrail_store::Kind::Geometry
        });
        let predicates = predicates.iter().map(NamedNode::as_str).collect();
        self.refresh(
            &predicates,
            Some(changes.iter()),
            changes.generation(),
            IndexChanges::Ids(geometries),
        );
    }

    /// Applies a transaction another store logged (#217: a follower replaying its leader's
    /// write-ahead log, read with [`tripletrail_store::log_changes`]) in one commit, and brings
    /// the caches up to date. The changes are taken one at a time and kept as ids, so a long
    /// transaction is never in memory as text (#1594); an error among them commits nothing. The
    /// changes are applied in order, each as it is: an insert of a quad present or a removal of
    /// one absent does nothing, so applying a run of transactions again onto a store that has
    /// them leaves it as it is. It writes also where the store refuses writes of its own, so it
    /// is for replication only: [`Engine::change_quads`] is for any other write. Only on the
    /// tripletrail store.
    pub fn apply_logged(
        &self,
        changes: impl IntoIterator<Item = Result<(bool, Quad), tripletrail_store::StoreError>>,
    ) -> Result<(), Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Following a write-ahead log needs the tripletrail store".to_owned(),
            ));
        };
        let mut _reading = None;
        let ((), applied) = store
            .transaction_from_leader(|t| {
                _reading = self.reading();
                apply_changes(t, changes)
            })
            .map_err(DatasetError::from)?;
        self.refresh_changes(&applied);
        Ok(())
    }

    /// Removes (`false`) and adds (`true`) exactly these quads, in order, in one transaction,
    /// and brings the caches up to date. Unlike a SPARQL update it can name a blank node of the
    /// data. A write of the store's own: refused where a SPARQL update is, as on a leader that
    /// has become a follower (#1656). Only on the tripletrail store.
    pub fn change_quads(
        &self,
        changes: impl IntoIterator<Item = (bool, Quad)>,
    ) -> Result<(), Error> {
        self.try_change_quads(changes.into_iter().map(Ok))
    }

    /// [`Engine::change_quads`] for changes that are made as they are written, such as the
    /// triples of a query's results: an error among them writes nothing, and is the answer.
    pub fn try_change_quads(
        &self,
        changes: impl IntoIterator<Item = Result<(bool, Quad), Error>>,
    ) -> Result<(), Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Changing quads one by one needs the tripletrail store".to_owned(),
            ));
        };
        let _limit = self.limit_check();
        let mut _reading = None;
        let mut failed = None;
        let written = store.transaction_with_changes(|t| {
            _reading = self.reading();
            apply_changes(
                t,
                changes.into_iter().map(|c| {
                    c.map_err(|e| {
                        failed = Some(e);
                        tripletrail_store::StoreError::Unsupported(
                            "the changes could not be read".to_owned(),
                        )
                    })
                }),
            )
        });
        if let Some(e) = failed {
            return Err(e);
        }
        let ((), applied) = written.map_err(DatasetError::from)?;
        self.refresh_changes(&applied);
        Ok(())
    }

    /// Whether [`Engine::change_quads`] would write these: the error of a write that the shapes
    /// refuse ([`Engine::check_writes`]), without writing anything.
    pub fn check_changes(
        &self,
        changes: impl IntoIterator<Item = (bool, Quad)>,
    ) -> Result<(), Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Ok(());
        };
        let _limit = self.limit_check();
        let mut _reading = None;
        store
            .check_transaction(|t| {
                _reading = self.reading();
                apply_changes(t, changes.into_iter().map(Ok))
            })
            .map_err(DatasetError::from)?;
        Ok(())
    }

    /// RDFS entailment (#187): makes the named graph `into` hold the triples the RDFS rules
    /// derive from the other graphs ([`tripletrail_store::entail`]), in one transaction, and
    /// says how many it holds, added and removed. Run again after the data changes. Only on
    /// the tripletrail store.
    pub fn entail_rdfs(
        &self,
        into: NamedNodeRef<'_>,
    ) -> Result<tripletrail_store::entail::Entailed, Error> {
        self.entail(into, tripletrail_store::entail::Regime::Rdfs)
    }

    /// [`Engine::entail_rdfs`] under a regime: RDFS, or RDFS with the OWL 2 RL rules
    /// [`tripletrail_store::entail::Regime::OwlRl`] lists.
    pub fn entail(
        &self,
        into: NamedNodeRef<'_>,
        regime: tripletrail_store::entail::Regime,
    ) -> Result<tripletrail_store::entail::Entailed, Error> {
        self.entail_at_most(into, regime, usize::MAX)
    }

    /// [`Engine::entail`] that gives at most `most` triples: with more, the graph stays as it
    /// was, and the error is [`tripletrail_store::StoreError::EntailmentTooLarge`].
    pub fn entail_at_most(
        &self,
        into: NamedNodeRef<'_>,
        regime: tripletrail_store::entail::Regime,
        most: usize,
    ) -> Result<tripletrail_store::entail::Entailed, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Entailment needs the tripletrail store".to_owned(),
            ));
        };
        if let Some((kept, kept_regime)) = store.kept_entailment()
            && kept.as_ref() == into
            && kept_regime != regime
        {
            return Err(Error::Request(format!(
                "{into} holds the {} entailment this dataset keeps: entail into another graph",
                regime_name(kept_regime)
            )));
        }
        // The engine's cancellation (a pipeline step's timeout, say) stops it (#647): the
        // graph then stays as it was.
        let _limit = self.limit_check();
        let mut _reading = None;
        let cancelled = || self.is_cancelled();
        let bounds = tripletrail_store::entail::Bounds::new(&cancelled).at_most(most);
        let (count, changes) = store
            .transaction_with_changes(|t| {
                _reading = self.reading();
                Ok::<_, tripletrail_store::StoreError>(t.entail_until(into, regime, &bounds))
            })
            .map_err(DatasetError::from)?;
        self.refresh_changes(&changes);
        if let Some(most) = bounds.exceeded() {
            return Err(
                DatasetError::from(tripletrail_store::StoreError::EntailmentTooLarge(most)).into(),
            );
        }
        count.ok_or_else(|| oxigraph::sparql::QueryEvaluationError::Cancelled.into())
    }

    /// What the dataset contradicts by the OWL 2 RL consistency rules (#187), in all its
    /// graphs: how many contradictions (up to `entail::CAP`), and the first `limit`. Run it after
    /// [`Self::entail`], which writes what the checks read (types through sub classes, say).
    /// The engine's cancellation stops it with what it found so far.
    /// `entailed` is the graph [`Self::entail`] wrote: lists are read outside it.
    pub fn inconsistencies(
        &self,
        limit: usize,
        entailed: Option<NamedNodeRef<'_>>,
    ) -> Result<tripletrail_store::entail::Inconsistencies, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Consistency checks need the tripletrail store".to_owned(),
            ));
        };
        let snapshot = store.snapshot();
        let entailed = entailed.and_then(|g| snapshot.term_id(g.into()));
        Ok(tripletrail_store::entail::inconsistencies(
            &snapshot,
            entailed,
            limit,
            &|| self.is_cancelled(),
        ))
    }

    /// Keeps the named graph `into` holding the RDFS entailment of the other graphs (#187)
    /// from now on, or stops (`None`): entails once, then every write brings it up to date in
    /// its own commit ([`tripletrail_store::Store::set_rdfs_entailment`]). Moved to another
    /// graph, the one it was kept in is emptied; stopped, the graph stays as it is (as data,
    /// no longer kept). Only on the tripletrail store.
    pub fn set_rdfs_entailment(
        &self,
        into: Option<NamedNode>,
    ) -> Result<Option<tripletrail_store::entail::Entailed>, Error> {
        self.set_entailment(into, tripletrail_store::entail::Regime::Rdfs)
    }

    /// [`Engine::set_rdfs_entailment`] under a regime: OWL 2 RL keeps the OWL 2 RL
    /// entailment (see [`tripletrail_store::Store::set_entailment`] for which writes it follows
    /// from their triples and which entail again).
    pub fn set_entailment(
        &self,
        into: Option<NamedNode>,
        regime: tripletrail_store::entail::Regime,
    ) -> Result<Option<tripletrail_store::entail::Entailed>, Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(format!(
                "{} entailment needs the tripletrail store",
                regime_name(regime)
            )));
        };
        // Moved to another graph: the old one is emptied, or its triples, no longer kept,
        // would read as data.
        if let Some(old) = store.rdfs_entailment()
            && into.as_ref().is_some_and(|new| *new != old)
        {
            store.set_rdfs_entailment(None);
            let quads: Vec<Quad> = store
                .quads_for_pattern(None, None, None, Some(old.as_ref().into()))
                .collect();
            let mut _reading = None;
            let ((), changes) = store
                .transaction_with_changes(|t| {
                    _reading = self.reading();
                    t.remove_all(&quads);
                    Ok::<_, tripletrail_store::StoreError>(())
                })
                .map_err(DatasetError::from)?;
            self.refresh_changes(&changes);
        }
        store.set_entailment(into.clone(), regime);
        into.map(|g| self.entail(g.as_ref(), regime)).transpose()
    }

    /// The graph kept holding the entailment and its rules, if any (see
    /// [`Engine::set_entailment`]).
    pub fn kept_entailment(&self) -> Option<(NamedNode, tripletrail_store::entail::Regime)> {
        match &self.store {
            Dataset::TripleTrail(store) => store.kept_entailment(),
            Dataset::Oxigraph(_) => None,
        }
    }

    /// The graph kept holding the RDFS entailment, if any (see
    /// [`Engine::set_rdfs_entailment`]).
    pub fn rdfs_entailment(&self) -> Option<NamedNode> {
        match &self.store {
            Dataset::TripleTrail(store) => store.rdfs_entailment(),
            Dataset::Oxigraph(_) => None,
        }
    }

    /// Brings what is derived from the data up to date after writes of quads with the given
    /// predicates: networks whose edge query reads none of them are kept, and the spatial index
    /// is patched by `geometries` rather than dropped (none: the write touched no geometry
    /// literal and no `geo:asWKT` object). With `changes`, the
    /// quads the write added and removed (each once), the numeric range columns are patched
    /// too; without, those of the predicates are dropped. `generation`: the store generation
    /// the write's commit made, if known (the range columns are tied to it, #328).
    fn refresh(
        &self,
        predicates: &HashSet<&str>,
        changes: Option<impl IntoIterator<Item = (bool, Quad)>>,
        generation: Option<u64>,
        geometries: IndexChanges,
    ) {
        self.patch(predicates, changes, generation, geometries);
        // Only now, with the index patched: the index holds the commit's quads if it held the
        // previous commit's.
        let _index = self.spatial.index.lock_unpoisoned();
        next_indexed_at(&self.spatial.indexed_at, generation);
        self.spatial.queued(|q| q.committed(generation));
        drop(_index);
        // The hidden sets reads asked for lately, for the new generation (enterprise #110).
        self.rows_written();
    }

    /// See [`Engine::refresh`].
    fn patch(
        &self,
        predicates: &HashSet<&str>,
        changes: Option<impl IntoIterator<Item = (bool, Quad)>>,
        generation: Option<u64>,
        geometries: IndexChanges,
    ) {
        if predicates.is_empty() {
            return;
        }
        self.spatial.counts.lock_unpoisoned().invalidate(predicates);
        match changes {
            Some(changes) => {
                let committed = match &self.store {
                    Dataset::TripleTrail(store) => Some((store, generation)),
                    Dataset::Oxigraph(_) => None,
                };
                self.spatial.ranges.apply(changes, committed);
            }
            None => self.spatial.ranges.invalidate(predicates.iter().copied()),
        }
        {
            let mut non_geometry = self.spatial.non_geometry.lock_unpoisoned();
            self.spatial.writes.fetch_add(1, Ordering::SeqCst);
            non_geometry.retain(|p, _| !predicates.contains(p.as_str()));
        }
        self.networks.invalidate_for(predicates, generation);
        if geometries.is_empty() {
            return;
        }
        let mut index = self.spatial.index.lock_unpoisoned();
        self.spatial.generation.fetch_add(1, Ordering::SeqCst);
        let mut dropped = false;
        if let Some(i) = index.as_mut()
            && geometries.apply(i, &self.store).is_err()
        {
            self.spatial.keep(&mut index, None);
            dropped = true;
        }
        self.spatial.queued(|q| {
            q.push(geometries);
            q.committed(generation);
        });
        // With the index, so a reader never sees the patched index at the old generation.
        next_indexed_at(&self.spatial.indexed_at, generation);
        drop(index);
        // A warm engine builds a dropped index again at once, as `drop_index` does (#1082).
        if dropped && self.spatial.warm.load(Ordering::Relaxed) {
            self.build_index_in_background();
        }
    }

    /// The spatial index, built on first use after any change to the data.
    ///
    /// The build runs without holding the index lock, so writes go on meanwhile. What they
    /// change is queued and applied to the index before it is kept (#2434). A build overtaken
    /// by a write that can't be applied (a bulk load, which drops the index) is thrown away and
    /// done again (a few times at most; then the last one serves the query that asked without
    /// being kept).
    pub fn spatial_index(&self) -> Result<Arc<SpatialIndex>, Error> {
        if let Some(i) = &*self.spatial.index.lock_unpoisoned() {
            return Ok(Arc::clone(i));
        }
        // A build looks the ids of a snapshot up in the store.
        let _reading = self.reading();
        let _building = self.spatial.build.lock_unpoisoned();
        const ATTEMPTS: usize = 3;
        for attempt in 1..=ATTEMPTS {
            if let Some(i) = &*self.spatial.index.lock_unpoisoned() {
                return Ok(Arc::clone(i));
            }
            // Before the store is read: a write that the build may miss is queued.
            let index = self.spatial.index.lock_unpoisoned();
            let store = match &self.store {
                Dataset::TripleTrail(s) => Some(s),
                Dataset::Oxigraph(_) => None,
            };
            let _queue = Queued::new(&self.spatial, store.map(|s| s.generation()));
            let generation = self.spatial.generation.load(Ordering::SeqCst);
            let predicates = self.spatial.predicates.lock_unpoisoned().clone();
            drop(index);
            // The index saved with the checkpoint the store holds, if any (#491).
            let checkpoint = store.and_then(|s| s.clean_checkpoint());
            let saved = checkpoint.as_ref().and_then(|(dir, key)| {
                SpatialIndex::open_saved(dir, &self.store, predicates.clone(), *key)
            });
            let opened = saved.is_some();
            #[cfg(test)]
            if self
                .spatial
                .failing_builds
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return Err(Error::Io(std::io::Error::other("failing build (test)")));
            }
            let mut built = Arc::new(match saved {
                Some(saved) => saved,
                None => SpatialIndex::build_with(&self.store, predicates)?,
            });
            #[cfg(test)]
            if let Some(during) = &*self.spatial.during_build.lock_unpoisoned() {
                during(self);
            }
            if let Some(at) = self.catch_up(&mut built)? {
                // Saved for the next start when the store still holds the checkpoint's quads:
                // until then, each checkpoint saves it (see `with_cache`).
                if let (Some(s), Some((dir, key))) = (store, checkpoint)
                    && self.spatial.generation.load(Ordering::SeqCst) == generation
                    && at == s.generation()
                    && s.clean_checkpoint().is_some_and(|(_, k)| k == key)
                {
                    if opened {
                        self.spatial.saves.lock_unpoisoned().last =
                            built.saved().map(|s| (s.clone(), generation));
                    } else {
                        save_index(
                            &self.spatial,
                            SaveJob {
                                _store: s.clone(),
                                index: Arc::clone(&built),
                                generation,
                                dir,
                                key,
                            },
                        );
                    }
                }
                return Ok(built);
            }
            if attempt == ATTEMPTS {
                return Ok(built);
            }
        }
        unreachable!()
    }

    /// Brings an index just built up to date with the writes that went on meanwhile (#2434),
    /// and keeps it: the store generation whose quads it holds, or `None` when it can't be
    /// brought up to date and is not kept.
    fn catch_up(&self, built: &mut Arc<SpatialIndex>) -> Result<Option<u64>, Error> {
        for round in 0.. {
            let mut index = self.spatial.index.lock_unpoisoned();
            let (next, others) = match &mut *self.spatial.queue.lock_unpoisoned() {
                Some(queue) => (queue.next(round), queue.others_changed()),
                None => return Ok(None),
            };
            match next {
                index_writes::Next::Lost => return Ok(None),
                index_writes::Next::Last(changes, at) => {
                    index_writes::catch_up(built, &self.store, &changes)?;
                    if others {
                        Arc::make_mut(built).recount_others(&self.store)?;
                    }
                    self.spatial.keep(&mut index, Some(Arc::clone(built)));
                    self.spatial.indexed_at.store(at, Ordering::SeqCst);
                    return Ok(Some(at));
                }
                index_writes::Next::More(changes) => {
                    drop(index);
                    index_writes::catch_up(built, &self.store, &changes)?;
                }
            }
        }
        Ok(None)
    }

    /// Waits until the spatial index saves that checkpoints asked for are written (#491): they
    /// are written on a thread of their own, so that a checkpoint does not wait for them. For a
    /// server that stops, and for tests.
    pub fn wait_for_saved_index(&self) {
        wait_for_saves(&self.spatial, None);
    }

    /// Sets which predicates' geometry literals the spatial index holds: every predicate by
    /// default. A FILTER on geometries the index leaves out is evaluated row by row. Drops the
    /// index, which is built again on first use.
    pub fn set_indexed_predicates(&self, predicates: IndexedPredicates) {
        *self.spatial.predicates.lock_unpoisoned() = predicates;
        self.drop_index();
    }

    /// Makes the default graph of queries and updates the union of all graphs (the default
    /// graph and every named graph), as Jena's `unionDefaultGraph` does, or the default graph
    /// alone again (the default). A query with `FROM`, a query given its own dataset and an
    /// update operation with `USING` keep theirs. Inserts and deletes without `GRAPH` still go
    /// to the real default graph. The spatial rewrite and the planner work as on the default
    /// graph, the rewrite's estimates counting every graph (#89); the nearest-neighbour
    /// shortcut, the range index and the parallel aggregates are left out on the union.
    pub fn set_union_default_graph(&self, union: bool) {
        self.spatial
            .union_default_graph
            .store(union, Ordering::Relaxed);
    }

    /// See [`Engine::set_union_default_graph`].
    pub fn union_default_graph(&self) -> bool {
        self.spatial.union_default_graph.load(Ordering::Relaxed)
    }

    /// Indexes the literals of these properties for full-text search (`tt:search`,
    /// `text:query`, #188) too, besides [`text::INDEXED`], as the fields of a jena-text entity
    /// map. The indexes are built again on the next search.
    pub fn set_text_properties(&self, extra: &[NamedNode]) {
        *self.text_properties.lock_unpoisoned() = text::properties_with(extra);
        self.text.clear();
        self.text_views.lock_unpoisoned().clear();
    }

    /// At most this many searches with a cancellation token wait longer than a moment while the
    /// full-text index is built; the others fail with [`Error::IndexBuilding`]. All wait when it
    /// is not set.
    pub fn set_text_waiting(&self, most: usize) {
        self.text.set_waiting(most);
    }

    /// The properties full-text search indexes: [`text::INDEXED`], then the dataset's own
    /// ([`Engine::set_text_properties`]).
    pub fn text_properties(&self) -> Arc<[NamedNode]> {
        Arc::clone(&self.text_properties.lock_unpoisoned())
    }

    /// [`Self::union_default_graph`] on a store that has named graphs: without, the union of
    /// all graphs is the default graph, and the default graph's id-level rewrites (counts,
    /// rows, ranges) answer it (#808).
    fn reads_named_graphs_as_default(&self) -> bool {
        self.union_default_graph()
            && match &self.store {
                Dataset::TripleTrail(s) => s.snapshot().has_named_graphs(),
                Dataset::Oxigraph(_) => true,
            }
    }

    /// The union of all graphs as a query dataset, when the engine reads it as its default
    /// graph.
    fn union_dataset(&self) -> Option<QueryDataset> {
        self.reads_named_graphs_as_default().then(union_dataset)
    }

    /// A query for the engine's evaluator, on the union of all graphs if the engine reads it
    /// as its default graph (for the rewrite's own queries).
    /// [`Self::prepare`], evaluated on `dataset` when given.
    fn prepare_in(
        &self,
        query: spargebra::Query,
        dataset: Option<&QueryDataset>,
    ) -> oxigraph::sparql::PreparedSparqlQuery {
        let mut prepared = self.prepare(query);
        if let Some(d) = dataset {
            *prepared.dataset_mut() = d.clone();
        }
        prepared
    }

    /// `query` planned and evaluated on `dataset` (else as the default graph is read), on the
    /// view `rows` gives when given (#202).
    fn execute_in(
        &self,
        query: spargebra::Query,
        dataset: Option<&QueryDataset>,
        rows: Option<(&Arc<RowFilter>, &tripletrail_store::Snapshot)>,
    ) -> Option<QueryResults<'static>> {
        let prepared = self.prepare_in(plan::plan_query(query), dataset);
        match rows {
            Some((filter, base)) => self
                .store
                .execute_with_rows(prepared, Arc::clone(filter), base.clone())
                .ok(),
            None => self.store.execute(prepared).ok(),
        }
    }

    /// [`SpatialContext::values_of`] on `dataset` (else as the default graph is read).
    fn values_in(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        var: &oxigraph::sparql::Variable,
        dataset: Option<&QueryDataset>,
        rows: Option<(&Arc<RowFilter>, &tripletrail_store::Snapshot)>,
    ) -> Option<Vec<oxigraph::model::Term>> {
        use spargebra::algebra::GraphPattern;
        let query = spargebra::Query::Select {
            dataset: None,
            pattern: GraphPattern::Distinct {
                inner: Box::new(GraphPattern::Project {
                    inner: Box::new(pattern.clone()),
                    variables: vec![var.clone()],
                }),
            },
            base_iri: None,
        };
        let QueryResults::Solutions(solutions) = self.execute_in(query, dataset, rows)? else {
            return None;
        };
        let mut out = Vec::new();
        for solution in solutions {
            if let Some(t) = solution.ok()?.get(var) {
                out.push(t.clone());
            }
        }
        Some(out)
    }

    /// [`SpatialContext::rows_of`] on `dataset` (else as the default graph is read).
    fn rows_in(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        variables: &[oxigraph::sparql::Variable],
        dataset: Option<&QueryDataset>,
        rows: Option<(&Arc<RowFilter>, &tripletrail_store::Snapshot)>,
    ) -> Option<Vec<Vec<Option<oxigraph::model::Term>>>> {
        use spargebra::algebra::GraphPattern;
        let query = spargebra::Query::Select {
            dataset: None,
            pattern: GraphPattern::Project {
                inner: Box::new(pattern.clone()),
                variables: variables.to_vec(),
            },
            base_iri: None,
        };
        let QueryResults::Solutions(solutions) = self.execute_in(query, dataset, rows)? else {
            return None;
        };
        // Each row holds its own text of its terms: a large geometry that many rows share would
        // take the memory of all of them. Past the limit the caller reads the geometries alone.
        let most = self
            .query_memory()
            .map_or(MAX_ROWS_BYTES, |b| (b / 4).min(MAX_ROWS_BYTES));
        let mut bytes = 0usize;
        let mut out = Vec::new();
        for solution in solutions {
            let solution = solution.ok()?;
            let row: Vec<Option<oxigraph::model::Term>> =
                variables.iter().map(|v| solution.get(v).cloned()).collect();
            bytes += row
                .iter()
                .flatten()
                .map(|t| match t {
                    oxigraph::model::Term::NamedNode(n) => n.as_str().len(),
                    oxigraph::model::Term::Literal(l) => l.value().len(),
                    _ => 0,
                })
                .sum::<usize>();
            if bytes > most {
                return None;
            }
            out.push(row);
        }
        Some(out)
    }

    /// The side of a spatial join that a sub-select and `triples` make, for
    /// [`SpatialContext::side_ids_each`] (#1688): the sub-select is evaluated on its own, and
    /// its rows, as term ids, are extended by the triples, up to about `bytes` of them at a
    /// time. `None` also when one of its values is unbound or no term of the store.
    fn side_from_sub_select(
        &self,
        store: &tripletrail_store::Store,
        (sub_select, triples): (
            &spargebra::algebra::GraphPattern,
            &[spargebra::term::TriplePattern],
        ),
        var: &Variable,
        tests: Option<&spargebra::algebra::Expression>,
        bytes: usize,
        each: &mut dyn FnMut(tripletrail_spatial::IdSide) -> bool,
    ) -> Option<bool> {
        use tripletrail_store::{GraphSelector, IdRows, TermId};
        let mut variables = Vec::new();
        sub_select.on_in_scope_variable(|v| {
            if !variables.contains(v) {
                variables.push(v.clone());
            }
        });
        let bound = variables.len();
        if bound == 0 {
            return None;
        }
        let query = spargebra::Query::Select {
            dataset: None,
            pattern: sub_select.clone(),
            base_iri: None,
        };
        let QueryResults::Solutions(solutions) = self.execute_in(query, None, None)? else {
            return None;
        };
        let mut seed: Vec<TermId> = Vec::new();
        for solution in solutions {
            let solution = solution.ok()?;
            for v in &variables[..bound] {
                seed.push(store.term_id(solution.get(v)?.as_ref())?);
            }
        }
        // Under the union default graph (#784) `side_of` makes the rows distinct, which would
        // lose the copies a sub-select without DISTINCT may give.
        let graph = if self.union_default_graph() {
            let mut rows = HashSet::new();
            if !seed.chunks_exact(bound).all(|r| rows.insert(r)) {
                return None;
            }
            GraphSelector::All
        } else {
            GraphSelector::Default
        };
        side_variables(var, triples, &mut variables);
        let geometry = variables.iter().position(|v| v == var)?;
        let snapshot = store.snapshot();
        let compiled = snapshot.compile_bgp(triples, &variables)?;
        if compiled.empty {
            seed.clear();
        }
        let columns = compiled.columns.len();
        let per_row = columns * size_of::<TermId>() + tripletrail_spatial::GEOMETRY_BYTES;
        let part = (bytes / per_row).max(1).saturating_mul(bound);
        let cancelled = || self.is_cancelled();
        // The geometry's column first, as `side_of` reads it.
        let mut named = variables.clone();
        named.swap(0, geometry);
        // Without rows, one empty part: the join has its variables.
        let parts = seed
            .chunks(part)
            .chain(seed.is_empty().then_some(&seed[..]));
        for part in parts {
            let mut ids = Vec::with_capacity(part.len() / bound * columns);
            for row in part.chunks_exact(bound) {
                ids.extend_from_slice(row);
                ids.resize(ids.len() + columns - bound, TermId(0));
            }
            let mut rows = IdRows {
                width: columns,
                ids,
            };
            if !triples.is_empty() && !part.is_empty() {
                rows = snapshot.join_ids_from(&compiled.triples, rows, bound, graph, &cancelled)?;
            }
            for row in rows.ids.chunks_exact_mut(columns) {
                row.swap(0, geometry);
            }
            if !each(self.side_of(store, &snapshot, rows, &named, graph, tests)?) {
                return Some(false);
            }
        }
        Some(true)
    }

    fn prepare(&self, query: spargebra::Query) -> oxigraph::sparql::PreparedSparqlQuery {
        let mut prepared = self.evaluator().for_query(query);
        if let Some(d) = self.union_dataset() {
            *prepared.dataset_mut() = d;
        }
        prepared
    }

    /// How many parts of queries by callers limited to some graphs or rows (graph grants, row
    /// rules) the count and id-row shortcuts answered (#204), for tests.
    #[doc(hidden)]
    pub fn view_shortcuts_taken(&self) -> u64 {
        self.view_shortcuts.load(Ordering::Relaxed)
    }

    /// How many queries ordered by `DESC(tt:cosine(…))` under a `LIMIT` the vector index
    /// answered, for tests.
    #[doc(hidden)]
    pub fn cosine_orders_answered(&self) -> u64 {
        self.cosine_orders.load(Ordering::Relaxed)
    }

    /// How many vectors of one length a `tt:nearest` index needs before it makes a graph
    /// (HNSW) of them and searches it, approximately ([`vector::GRAPH_MIN`] by default).
    /// 0 keeps every search exact.
    pub fn set_vector_graph_min(&self, n: usize) {
        let n = if n == 0 { usize::MAX } else { n };
        self.vector_graph_min.store(n, Ordering::Relaxed);
    }

    /// The offset the temporal functions (`tt:period` and the rest, #300) read a date or
    /// date-time without a timezone at, in minutes east of UTC (0, UTC, by default):
    /// `"2026-11-26"^^xsd:date` is the day from 2026-11-25T23:00:00Z at 60. A call that gives
    /// its own (`tt:period(x, "+01:00")`) uses that. [`temporal::parse_offset`] reads `+01:00`.
    pub fn set_time_offset(&self, minutes: i64) {
        if self.time_offset.swap(minutes, Ordering::Relaxed) != minutes {
            // Answers kept at another offset would be wrong now.
            self.results.clear();
        }
    }

    /// Declares where the validity of entities is (#302), for `tt:validity`, `tt:validAt` and
    /// `tt:validDuring`: [`validity::declarations`] reads them from a shapes graph
    /// (`tts:validity`, and the map's `tts:time`). Replaces a source set before.
    pub fn set_validity(&self, declarations: Vec<validity::Declaration>) {
        let declarations = Arc::new(declarations);
        self.set_validity_source(Arc::new(move |_| Arc::clone(&declarations)));
    }

    /// Reads the validity declarations from `source` each time a query is parsed (#302): the
    /// server's, which follows the dataset's shapes. Answers kept from other declarations are
    /// dropped when it gives new ones (a different `Arc`).
    pub fn set_validity_source(&self, source: validity::Source) {
        *self
            .validity
            .source
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(source);
    }

    /// The validity declarations queries are parsed with now.
    pub fn validity(&self) -> Arc<Vec<validity::Declaration>> {
        let source = self
            .validity
            .source
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(source) = source else {
            return Arc::clone(&self.validity.none);
        };
        let now = source(self);
        let mut seen = self.validity.seen.lock().unwrap_or_else(|e| e.into_inner());
        if !seen.as_ref().is_some_and(|s| Arc::ptr_eq(s, &now)) {
            if seen.is_some() {
                // Answers kept with other declarations would be wrong now.
                self.results.clear();
            }
            *seen = Some(Arc::clone(&now));
        }
        now
    }

    /// Runs `parse` with this engine's validity declarations.
    fn with_validity<T>(&self, parse: impl FnOnce() -> T) -> T {
        let declarations = self.validity();
        validity::scoped(declarations, self.time_offset(), parse)
    }

    /// The offset of [`Engine::set_time_offset`], in minutes.
    pub fn time_offset(&self) -> i64 {
        self.time_offset.load(Ordering::Relaxed)
    }

    /// Turns the spatial FILTER rewrite on or off (on by default; off is for comparisons).
    pub fn set_spatial_rewrite(&self, enabled: bool) {
        self.spatial.enabled.store(enabled, Ordering::Relaxed);
    }

    /// Turns the spatial rewrite's cost model on or off (on by default). Off, the rewrite
    /// gets no estimates and makes its choices by fixed rules: every constant test gets its
    /// candidates as a `VALUES` block, and a join evaluates both sides to pick the one to probe
    /// the index with. For comparisons.
    pub fn set_cost_model(&self, enabled: bool) {
        self.spatial.costed.store(enabled, Ordering::Relaxed);
    }

    /// Lets the cost model answer a join of two large sides with the sweep-line join (on by
    /// default). Off, every join probes the index once per geometry of one side, as without
    /// the cost model. For comparisons.
    pub fn set_sweep_join(&self, enabled: bool) {
        self.spatial.sweep.store(enabled, Ordering::Relaxed);
    }

    /// What the spatial rewrite did for the most recent query, the cost model's decisions
    /// included.
    pub fn last_spatial_stats(&self) -> RewriteStats {
        self.spatial.last.lock_unpoisoned().clone()
    }

    /// About how many triples match a pattern (`None` positions match anything), in the
    /// default graph or, with `all_graphs`, in any graph: what the spatial rewrite's cost model
    /// is told. On the tripletrail store it is read from the quad indexes' block index; on
    /// Oxigraph's store the matches are counted, up to 250 000. Cached until a write touches
    /// the predicate.
    pub fn estimate_triples(
        &self,
        subject: Option<&Term>,
        predicate: Option<&NamedNode>,
        object: Option<&Term>,
        all_graphs: bool,
    ) -> Option<usize> {
        let key: CountKey = (
            subject.cloned(),
            predicate.cloned(),
            object.cloned(),
            all_graphs,
        );
        if let Some(n) = self.spatial.counts.lock_unpoisoned().entries.get(&key) {
            return Some(*n);
        }
        let subject = match subject {
            None => None,
            Some(Term::NamedNode(n)) => Some(NamedOrBlankNodeRef::from(n.as_ref())),
            Some(Term::BlankNode(b)) => Some(b.as_ref().into()),
            // A literal subject matches nothing.
            Some(_) => return Some(0),
        };
        let graph = (!all_graphs).then_some(GraphNameRef::DefaultGraph);
        let n = self
            .store
            .estimate_len(
                subject,
                predicate.map(NamedNode::as_ref),
                object.map(Term::as_ref),
                graph,
                COUNT_CAP,
            )
            .ok()?;
        let mut counts = self.spatial.counts.lock_unpoisoned();
        if counts.entries.len() >= COUNTS_KEPT {
            counts.entries.clear();
        }
        counts.entries.insert(key, n);
        Some(n)
    }

    /// Drops everything derived from the data (routing graphs, spatial index, cached
    /// results), so it is
    /// rebuilt on next use. The engine keeps them in step with its own writes
    /// ([`Engine::load`], [`Engine::update`]...); call this after writing to [`Engine::store`]
    /// directly.
    pub fn invalidate(&self) {
        // A write whose changes are not known: a load, a store written to directly.
        not_counted();
        self.networks.invalidate();
        self.results.clear();
        self.drop_index();
        self.spatial.counts.lock_unpoisoned().entries.clear();
        self.spatial.ranges.clear();
        let mut non_geometry = self.spatial.non_geometry.lock_unpoisoned();
        self.spatial.writes.fetch_add(1, Ordering::SeqCst);
        non_geometry.clear();
    }

    /// Drops the spatial index; a warm engine starts building the next one at once.
    /// The spatial index holding only the geometries that `readable` graphs hold (#203), or
    /// `None` when there is none to give: no index, or a store without write generations
    /// (Oxigraph's), whose views could not be kept up to date. Kept for a few views, until
    /// the next write.
    fn view_index(&self, readable: &ReadableGraphs) -> Option<Arc<SpatialIndex>> {
        const VIEWS_KEPT: usize = 8;
        let Dataset::TripleTrail(store) = &self.store else {
            return None;
        };
        let key = readable.fingerprint();
        let generation = store.generation();
        // A view is made from the index as it is now, which a write that has committed may
        // not have patched yet: it is kept for the index's generation too, so a patch makes
        // the next query make it again.
        let built_on = self.spatial.generation.load(Ordering::SeqCst);
        if let Some((_, _, _, view)) = self
            .spatial
            .views
            .lock_unpoisoned()
            .iter()
            .find(|(k, g, i, _)| *k == key && *g == generation && *i == built_on)
        {
            return Some(Arc::clone(view));
        }
        let index = self.spatial_index().ok()?;
        let mut graphs: Vec<GraphNameRef<'_>> =
            readable.named.iter().map(|n| n.as_ref().into()).collect();
        if readable.default_graph {
            graphs.push(GraphNameRef::DefaultGraph);
        }
        // A geometry is seen when a readable graph holds a quad with it as the object.
        let view = Arc::new(index.retain(&|_, literal| {
            graphs.iter().any(|g| {
                self.store
                    .quads_for_pattern(None, None, Some(literal.as_ref().into()), Some(*g))
                    .next()
                    .is_some()
            })
        }));
        if store.generation() == generation
            && self.spatial.generation.load(Ordering::SeqCst) == built_on
        {
            let mut views = self.spatial.views.lock_unpoisoned();
            views.retain(|(_, g, _, _)| *g == generation);
            if views.len() >= VIEWS_KEPT {
                views.remove(0);
            }
            views.push((key, generation, built_on, Arc::clone(&view)));
        }
        Some(view)
    }

    /// The spatial index holding only the geometries that a view without what `rows` hides
    /// shows (#202), in the `readable` graphs (all without): those a visible quad has as
    /// its object. Kept as [`Engine::view_index`]'s views are, by what the filter hides.
    fn rows_index(
        &self,
        readable: Option<&ReadableGraphs>,
        rows: &RowFilter,
        filtered: &tripletrail_store::Snapshot,
    ) -> Option<Arc<SpatialIndex>> {
        const VIEWS_KEPT: usize = 8;
        let generation = filtered.generation()?;
        let key = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            "rows".hash(&mut hasher);
            readable.map(ReadableGraphs::fingerprint).hash(&mut hasher);
            rows.fingerprint().hash(&mut hasher);
            hasher.finish()
        };
        // A view is made from the index as it is now, which a write that has committed may
        // not have patched yet: it is kept for the index's generation too, so a patch makes
        // the next query make it again.
        let built_on = self.spatial.generation.load(Ordering::SeqCst);
        if let Some((_, _, _, view)) = self
            .spatial
            .views
            .lock_unpoisoned()
            .iter()
            .find(|(k, g, i, _)| *k == key && *g == generation && *i == built_on)
        {
            return Some(Arc::clone(view));
        }
        let index = self.spatial_index().ok()?;
        // Whether the index holds the snapshot's quads, read with it under its lock: a write
        // patches a copy of the index (`Arc::make_mut`) and moves `indexed_at` under the same
        // lock, so an index still in place and at the snapshot's generation is its data.
        let same_data = {
            let current = self.spatial.index.lock_unpoisoned();
            current.as_ref().is_some_and(|i| Arc::ptr_eq(i, &index))
                && self.spatial.indexed_at.load(Ordering::SeqCst) == generation
        };
        let graphs: Vec<Option<GraphNameRef<'_>>> = match readable {
            None => vec![None],
            Some(r) => r
                .named
                .iter()
                .map(|n| Some(n.as_ref().into()))
                .chain(r.default_graph.then_some(Some(GraphNameRef::DefaultGraph)))
                .collect(),
        };
        let shown = |literal: &oxigraph::model::Literal| {
            graphs.iter().any(|g| {
                filtered
                    .quads_for_pattern(None, None, Some(literal.as_ref().into()), *g)
                    .next()
                    .is_some()
            })
        };
        // Under row rules alone (#925): only the geometries of quads the filter hides can
        // be lost, and the filter's are known; every other geometry in the index is the
        // object of a quad the view shows. Looking each one up took 1.8 s for 712,000. Only
        // when the index holds the snapshot's data: one a write behind or ahead of it may hold
        // geometries the snapshot does not, which each literal's check leaves out.
        let lost: Option<std::collections::HashSet<tripletrail_store::TermId>> =
            (readable.is_none() && same_data)
                .then(|| filtered.hidden_geometries())
                .flatten()
                .map(|candidates| {
                    candidates
                        .into_iter()
                        .filter(|&id| {
                            filtered
                                .term(id)
                                .ok()
                                .is_none_or(|t| !matches!(t, Term::Literal(l) if shown(&l)))
                        })
                        .collect()
                });
        let view = match &lost {
            // Nothing lost: the index itself, shared.
            Some(lost) if lost.is_empty() => Arc::clone(&index),
            Some(lost) => Arc::new(index.retain(&|id, literal| match id {
                Some(id) if id.kind() == tripletrail_store::Kind::Geometry => !lost.contains(&id),
                _ => shown(literal),
            })),
            None => Arc::new(index.retain(&|_, literal| shown(literal))),
        };
        if self.spatial.generation.load(Ordering::SeqCst) == built_on {
            let mut views = self.spatial.views.lock_unpoisoned();
            views.retain(|(_, g, _, _)| *g == generation);
            if views.len() >= VIEWS_KEPT {
                views.remove(0);
            }
            views.push((key, generation, built_on, Arc::clone(&view)));
        }
        Some(view)
    }

    fn drop_index(&self) {
        let mut index = self.spatial.index.lock_unpoisoned();
        self.spatial.generation.fetch_add(1, Ordering::SeqCst);
        self.spatial.indexed_at.store(u64::MAX, Ordering::SeqCst);
        self.spatial.keep(&mut index, None);
        self.spatial.queued(index_writes::Queue::lose);
        drop(index);
        if self.spatial.warm.load(Ordering::Relaxed) {
            self.build_index_in_background();
        }
    }

    /// Builds the spatial index on a background thread, so that it is ready (or nearly) when
    /// the first spatial query comes, and from then on rebuilds it in the background whenever
    /// a write drops it (a bulk `load`, say) instead of on the next spatial query. For a
    /// server: call it once the data is loaded. Queries that need the index while it is
    /// being built wait for it; the others do not.
    pub fn warm_up(&self) {
        self.spatial.warm.store(true, Ordering::Relaxed);
        self.build_index_in_background();
    }

    /// Builds ahead the value-ordered columns that range FILTERs on numbers and dates read
    /// (#1327), for the default graph's predicates whose objects are mostly such values and
    /// have at most `max_values` distinct ones: the first such query after a start then does
    /// not wait for them. Columns that would take the range columns' heap past `max_bytes` are
    /// left out (#1331), for the first query that needs them to build. Answers how many were
    /// built and left out; `None` when the store can't tell which predicates hold such values
    /// (not the tripletrail store, or its counts not kept).
    pub fn warm_range_columns(&self, max_values: usize, max_bytes: usize) -> Option<RangeWarmUp> {
        range::warm(self, max_values, max_bytes)
    }

    fn build_index_in_background(&self) {
        if self.spatial.building.swap(true, Ordering::AcqRel) {
            return;
        }
        let engine = self.clone();
        std::thread::spawn(move || {
            // Cleared first: a write during the build drops what it builds and asks again.
            engine.spatial.building.store(false, Ordering::Release);
            engine.build_index_until_kept();
        });
    }

    /// Builds the spatial index until it is kept (#1082). A build can fail, or be overtaken by
    /// writes on every attempt and so not be kept; after the last write of a load nothing else
    /// asks for it, and `/$/ready` would wait for the first spatial query. So it is tried
    /// again, waiting longer each time, until an index is kept, a memory quota evicts it, or
    /// the engine is gone. One thread per engine retries: a background build that is not kept
    /// while another thread retries leaves it to that one.
    fn build_index_until_kept(&self) {
        let evictions = self.spatial.evictions.load(Ordering::SeqCst);
        let mut outcome = self.spatial_index();
        if self.spatial_index_kept() || self.spatial.retrying.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut wait = INDEX_RETRY_FIRST;
        loop {
            match &outcome {
                Err(e) => tripletrail_geo::messages::warning(format_args!(
                    "tripletrail: spatial index build failed, trying again in {} s: {e}",
                    wait.as_secs_f32()
                )),
                Ok(_) => tripletrail_geo::messages::warning(format_args!(
                    "tripletrail: spatial index built but not kept (writes went on), \
                     trying again in {} s",
                    wait.as_secs_f32()
                )),
            }
            std::thread::sleep(wait);
            // This thread holds the last clone of the engine (`_saves` is shared by the
            // clones): the dataset is closed or deleted. Other background builds hold one only
            // while they build, so this holds in the end.
            if Arc::strong_count(&self._saves) == 1
                || self.spatial.evictions.load(Ordering::SeqCst) != evictions
            {
                break;
            }
            outcome = self.spatial_index();
            if self.spatial_index_kept() {
                break;
            }
            wait = (wait * 2).min(INDEX_RETRY_MAX);
        }
        self.spatial.retrying.store(false, Ordering::Release);
    }

    fn spatial_index_kept(&self) -> bool {
        self.spatial.index.lock_unpoisoned().is_some()
    }

    /// Whether the spatial index is built: a spatial query would not build it, nor wait for a
    /// build. It stays built while a write patches it. Never waits itself.
    pub fn spatial_index_ready(&self) -> bool {
        self.spatial.built.load(Ordering::SeqCst)
    }

    /// Roughly the heap memory the engine holds for its dataset, by part (#225): what a
    /// memory quota counts. Memory-mapped files are not counted (the operating system pages
    /// them in and out); `None` on Oxigraph's store. An index being built or patched right
    /// now is left out until it is done.
    pub fn memory_use(&self) -> Option<MemoryUse> {
        let Dataset::TripleTrail(store) = &self.store else {
            return None;
        };
        let m = store.memory_use();
        let mut spatial: Vec<Arc<SpatialIndex>> = Vec::new();
        if let Ok(i) = self.spatial.index.try_lock() {
            spatial.extend(i.iter().cloned());
        }
        if let Ok(views) = self.spatial.views.try_lock() {
            spatial.extend(views.iter().map(|v| Arc::clone(&v.3)));
        }
        let mut text: Vec<Arc<text::TextIndex>> = Vec::new();
        text.extend(self.text.current());
        if let Ok(views) = self.text_views.try_lock() {
            for (_, slot) in views.iter() {
                if let Ok(i) = slot.try_lock() {
                    text.extend(i.iter().cloned());
                }
            }
        }
        // A view that is the whole index is the same one: counted once.
        fn once<T>(v: &mut Vec<Arc<T>>) {
            let mut seen: Vec<*const T> = Vec::new();
            v.retain(|a| {
                let p = Arc::as_ptr(a);
                !seen.contains(&p) && {
                    seen.push(p);
                    true
                }
            });
        }
        once(&mut spatial);
        once(&mut text);
        let mut vectors = 0;
        if let Ok(slots) = self.vectors.try_lock() {
            for (_, _, slot) in slots.iter() {
                if let Ok(i) = slot.try_lock() {
                    vectors += i.as_ref().map_or(0, |i| i.heap_size());
                }
            }
        }
        Some(MemoryUse {
            dictionary: m.dictionary,
            quads: m.quads,
            geometries: m.geometry_bytes,
            spatial_index: spatial.iter().map(|i| i.heap_size()).sum(),
            text_index: text.iter().map(|i| i.heap_size()).sum(),
            vector_indexes: vectors,
            range_indexes: self.spatial.ranges.heap_size(),
            result_cache: self.results.stats().bytes,
            routing_networks: self.networks().bytes(),
            union_copies: m.union_copies,
            string_ranks: m.string_ranks,
        })
    }

    /// Drops the indexes and caches queries build from the data, largest first, until the
    /// engine's memory (see [`Engine::memory_use`]) is at most `target` bytes or nothing is
    /// left to drop (#18): the full-text index, the spatial index, the vector indexes, the
    /// range indexes and the result cache, with their views for callers who see some graphs.
    /// Each is built again by the next query that needs it. The data, its dictionary, the
    /// parsed geometries and the routing networks (which keep a budget of their own) stay.
    /// Returns the parts dropped, by their names in [`MemoryUse`]; none on Oxigraph's store.
    pub fn evict_derived(&self, target: usize) -> Vec<&'static str> {
        let Some(m) = self.memory_use() else {
            return Vec::new();
        };
        let mut parts = [
            ("textIndex", m.text_index),
            ("spatialIndex", m.spatial_index),
            ("vectorIndexes", m.vector_indexes),
            ("rangeIndexes", m.range_indexes),
            ("resultCache", m.result_cache),
        ];
        parts.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        let mut total = m.total();
        let mut dropped = Vec::new();
        for (part, bytes) in parts {
            if total <= target || bytes == 0 {
                break;
            }
            match part {
                "textIndex" => {
                    self.text.clear();
                    self.text_views.lock_unpoisoned().clear();
                }
                "spatialIndex" => {
                    // Not built again at once, even on a warm engine: the next spatial query
                    // builds it.
                    let mut index = self.spatial.index.lock_unpoisoned();
                    self.spatial.generation.fetch_add(1, Ordering::SeqCst);
                    self.spatial.evictions.fetch_add(1, Ordering::SeqCst);
                    self.spatial.keep(&mut index, None);
                    self.spatial.queued(index_writes::Queue::lose);
                    drop(index);
                    self.spatial.views.lock_unpoisoned().clear();
                }
                "vectorIndexes" => {
                    // The slots are taken out of the list first: a slot's lock is held while
                    // its index is built, and waiting for it under the list's lock would hold
                    // up every vector query until that build ends.
                    let slots: Vec<_> = self
                        .vectors
                        .lock_unpoisoned()
                        .iter()
                        .map(|(_, _, slot)| Arc::clone(slot))
                        .collect();
                    for slot in slots {
                        *slot.lock_unpoisoned() = None;
                    }
                }
                "rangeIndexes" => self.spatial.ranges.clear(),
                _ => self.results.clear(),
            }
            total -= bytes;
            dropped.push(part);
        }
        dropped
    }

    /// Bulk-loads RDF (e.g. N-Triples or Turtle). Takes a format, or an [`RdfParser`] to set
    /// options such as the graph to load into (see also [`Engine::load_into`]). The
    /// document's blank nodes are its own, as with Jena's loaders: `_:b1` in two loads is two
    /// blank nodes (#840). [`Engine::load_with_blank_nodes`] can keep the labels instead.
    pub fn load(&self, parser: impl Into<RdfParser>, reader: impl Read) -> Result<(), Error> {
        self.load_with_blank_nodes(parser, reader, BlankNodes::PerLoad)
    }

    /// [`Engine::load`], keeping the document's blank node labels as written or not.
    pub fn load_with_blank_nodes(
        &self,
        parser: impl Into<RdfParser>,
        reader: impl Read,
        blank_nodes: BlankNodes,
    ) -> Result<(), Error> {
        let _limit = self.limit_check();
        let result = self
            .store
            .load_with_blank_nodes(parser, reader, blank_nodes);
        self.invalidate();
        Ok(result?)
    }

    /// Writes `quads` in one transaction, after emptying what `replace` names: a Graph Store
    /// `PUT` or `POST` of a small body (#702). Readers see the old content or the new, never
    /// an empty graph in between, and on disk it is one log entry. Unlike [`Engine::load`],
    /// the spatial index, counts and cached results are brought up to date from what changed,
    /// not dropped.
    pub fn write_quads(&self, replace: Replace<'_>, quads: Vec<Quad>) -> Result<(), Error> {
        let store = match &self.store {
            Dataset::TripleTrail(store) => store,
            Dataset::Oxigraph(_) => {
                match replace {
                    Replace::Nothing => {}
                    Replace::Graph(g) => self.store.clear_graph(g)?,
                    Replace::All => self.store.clear()?,
                }
                for q in &quads {
                    self.store.insert(q)?;
                }
                self.invalidate();
                return Ok(());
            }
        };
        let _limit = self.limit_check();
        let mut _reading = None;
        let ((), changes) = store
            .transaction_with_changes(|t| {
                _reading = self.reading();
                let graph = match replace {
                    Replace::Nothing => None,
                    Replace::Graph(g) => Some(Some(g)),
                    Replace::All => Some(None),
                };
                if let Some(graph) = graph {
                    let old: Vec<Quad> = t
                        .view()
                        .quads_for_pattern(None, None, None, graph)
                        .collect();
                    t.remove_all(&old);
                }
                t.insert_all(quads);
                Ok::<_, tripletrail_store::StoreError>(())
            })
            .map_err(DatasetError::from)?;
        self.refresh_changes(&changes);
        Ok(())
    }

    /// Bulk-loads RDF into a graph: the triples of the input (and the default-graph quads of
    /// a quad format) go to `graph`.
    pub fn load_into(
        &self,
        graph: impl Into<GraphName>,
        parser: impl Into<RdfParser>,
        reader: impl Read,
    ) -> Result<(), Error> {
        self.load(parser.into().with_default_graph(graph), reader)
    }

    /// Adds a quad, keeping the spatial index and the networks it doesn't affect.
    pub fn insert(&self, quad: &Quad) -> Result<(), Error> {
        let (changed, generation) = self.write_quad(true, quad)?;
        // Brought up to date from the quad: its ids are looked up now.
        let _reading = self.reading();
        self.refresh_quad(true, quad, changed, generation);
        Ok(())
    }

    /// Removes a quad, keeping the spatial index and the networks it doesn't affect.
    pub fn remove(&self, quad: &Quad) -> Result<(), Error> {
        let (changed, generation) = self.write_quad(false, quad)?;
        let _reading = self.reading();
        self.refresh_quad(false, quad, changed, generation);
        Ok(())
    }

    /// Adds or removes one quad: whether the store says it changed (`None`: it doesn't), and
    /// the generation its commit made (on the tripletrail store, when it changed).
    fn write_quad(&self, added: bool, quad: &Quad) -> Result<(Option<bool>, Option<u64>), Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            let changed = if added {
                self.store.insert_reporting(quad)?
            } else {
                self.store.remove_reporting(quad)?
            };
            return Ok((changed, None));
        };
        let _limit = self.limit_check();
        let (changed, changes) = store
            .transaction_with_changes(|t| {
                Ok::<_, tripletrail_store::StoreError>(if added {
                    t.insert(quad)
                } else {
                    t.remove(quad)
                })
            })
            .map_err(DatasetError::from)?;
        Ok((Some(changed), changes.generation()))
    }

    /// `changed`: whether the store says the quad was added or removed (`None`: it doesn't).
    /// `generation`: the one its commit made, if known.
    fn refresh_quad(
        &self,
        added: bool,
        quad: &Quad,
        changed: Option<bool>,
        generation: Option<u64>,
    ) {
        not_counted();
        if self.rdfs_entailment().is_some() {
            // The write changed the entailment too, which the store does not report.
            return self.invalidate();
        }
        let predicates = HashSet::from([quad.predicate.as_str()]);
        let geometry = touches_index(quad.predicate.as_ref(), &quad.object)
            .then(|| (added, quad.predicate.clone(), quad.object.clone()));
        let changes = changed.map(|c| c.then(|| (added, quad.clone())));
        self.refresh(
            &predicates,
            changes,
            generation,
            IndexChanges::Terms(geometry.into_iter().collect()),
        );
    }

    /// [`tripletrail_store::Store::store_id`] of the tripletrail store, which a write grant
    /// names ([`tripletrail_store::grant`]); `None` for other stores.
    pub fn store_id(&self) -> Option<u64> {
        match &self.store {
            Dataset::TripleTrail(store) => Some(store.store_id()),
            _ => None,
        }
    }

    /// Bulk-loads quads. Networks whose edge query reads none of the loaded predicates are
    /// kept, and the spatial index is patched with the loaded geometries.
    pub fn load_quads(&self, quads: impl IntoIterator<Item = Quad>) -> Result<(), Error> {
        not_counted();
        let mut predicates = HashSet::new();
        let mut geometries = Vec::new();
        let _limit = self.limit_check();
        let result = self.store.load_quads(quads.into_iter().inspect(|q| {
            if touches_index(q.predicate.as_ref(), &q.object) {
                geometries.push((true, q.predicate.clone(), q.object.clone()));
            }
            if !predicates.contains(&q.predicate) {
                predicates.insert(q.predicate.clone());
            }
        }));
        if result.is_err() || self.rdfs_entailment().is_some() {
            self.invalidate();
            return Ok(result?);
        }
        let _reading = self.reading();
        let predicates = predicates.iter().map(|p| p.as_str()).collect();
        self.refresh(
            &predicates,
            None::<[(bool, Quad); 0]>,
            None,
            IndexChanges::Terms(geometries),
        );
        Ok(())
    }
}

/// Whether a quad can change the spatial index: its object is a geometry literal, or it is a
/// `geo:asWKT` triple (whose other objects the index counts).
fn touches_index(predicate: NamedNodeRef<'_>, object: &Term) -> bool {
    predicate == AS_WKT
        || matches!(object, Term::Literal(l) if tripletrail_geo::is_geometry_datatype(l.datatype().as_str()))
}

impl Engine {
    /// The side of the rows `all` of a side's compiled pattern ([`Self::side_ids_each`]):
    /// made distinct under the union, its named variables, the tests of its own variables
    /// applied, and its geometries' boxes. `None` once the query is cancelled.
    fn side_of(
        &self,
        store: &tripletrail_store::Store,
        snapshot: &tripletrail_store::Snapshot,
        mut all: tripletrail_store::IdRows,
        variables: &[Variable],
        graph: tripletrail_store::GraphSelector,
        tests: Option<&spargebra::algebra::Expression>,
    ) -> Option<tripletrail_spatial::IdSide> {
        let cancelled = || self.is_cancelled();
        let width = variables.len();
        // Every graph's copy of a triple gave a row of its own: one each, as the union has.
        if graph == tripletrail_store::GraphSelector::All {
            let mut rows: Vec<&[tripletrail_store::TermId]> = all.rows().collect();
            rows.sort_unstable_by(|a, b| a.iter().map(|t| t.0).cmp(b.iter().map(|t| t.0)));
            rows.dedup();
            all = tripletrail_store::IdRows {
                width: all.width,
                ids: rows.concat(),
            };
        }
        // The named variables only.
        let mut ids = Vec::with_capacity(all.len() * width);
        for row in all.rows() {
            ids.extend_from_slice(&row[..width]);
        }
        let mut rows = tripletrail_store::IdRows { width, ids };
        if let Some(expr) = tests {
            let mut kept = Vec::new();
            split_conjuncts(expr, &mut kept);
            kept.retain(|c| idtree::filter_covered(c));
            if let Some(expr) = kept
                .into_iter()
                .cloned()
                .reduce(|a, b| spargebra::algebra::Expression::And(Box::new(a), Box::new(b)))
            {
                let table = idtree::Table {
                    vars: variables.to_vec(),
                    maybe: vec![false; width],
                    ones: rows.len(),
                    ids: rows.ids.clone(),
                };
                let snapshot = &snapshot.clone().with_stop(self.cancellation.clone());
                let eval = idtree::Eval {
                    snapshot,
                    cancelled: &cancelled,
                    graph,
                    columns: None,
                    named: None,
                    time_offset: self.time_offset(),
                };
                // Not evaluated on ids after all: every row, for the query's FILTER.
                match eval.filtered(&expr, table) {
                    Some(t) => {
                        rows = tripletrail_store::IdRows { width, ids: t.ids };
                    }
                    None if cancelled() => return None,
                    None => {}
                }
            }
        }
        let mut distinct: Vec<tripletrail_store::TermId> = rows
            .rows()
            .map(|r| r[0])
            .filter(|id| id.kind() == tripletrail_store::Kind::Geometry)
            .collect();
        distinct.sort_unstable_by_key(|id| id.0);
        distinct.dedup();
        // Bounding boxes only, read from the saved records on the query pool (#728) in parts
        // of at least 4096; the join parses the geometries it tests (#754). Empty and invalid
        // geometries meet nothing.
        let strict = tripletrail_geo::strict_crs();
        let geometries: Vec<_> =
            tripletrail_store::par::chunks_sized(distinct.len(), 8192, 4096, |range| {
                let part = &distinct[range];
                let mut out = Vec::with_capacity(part.len());
                for (i, &id) in part.iter().enumerate() {
                    // Each box is a read of the geometry's record, which on a large
                    // side that is not in memory takes minutes in all (#338).
                    if i % 4096 == 0 && self.is_cancelled() {
                        return None;
                    }
                    if let Some((crs, Some(bbox))) = store.geometry_bbox(id) {
                        // A projected one's box in the lon/lat frame, as saved,
                        // for a join across CRSs (#669).
                        let frame = (!strict && !crs.is_geographic())
                            .then(|| store.geometry_saved_frame_box(id))
                            .flatten()
                            .map(|b| b.map(f64::from));
                        out.push(tripletrail_spatial::SideGeometry {
                            id,
                            crs,
                            bbox,
                            frame,
                        });
                    }
                }
                Some(out)
            })
            .into_iter()
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect();
        let parse = snapshot.clone();
        let read = snapshot.clone();
        Some(tripletrail_spatial::IdSide {
            variables: variables.to_vec(),
            rows,
            geometry: 0,
            geometries,
            load: Arc::new(move |id| parse.geometry(id)),
            read: Arc::new(move |id| read.geometry_transient(id)),
        })
    }
}

/// The memory error of a query whose spatial join on term ids would have passed the query
/// memory (#811), as a hash join of the evaluator past it fails. From the query's own
/// rewrite statistics, not the engine's last ones, which another query may have replaced.
fn check_spatial_memory(over_memory: Option<usize>) -> Result<(), Error> {
    match over_memory {
        Some(limit) => Err(oxigraph::sparql::QueryEvaluationError::MemoryLimit(limit).into()),
        None => Ok(()),
    }
}

/// The conjuncts of `e` (`a && b && c` as `[a, b, c]`).
fn split_conjuncts<'e>(
    e: &'e spargebra::algebra::Expression,
    out: &mut Vec<&'e spargebra::algebra::Expression>,
) {
    match e {
        spargebra::algebra::Expression::And(a, b) => {
            split_conjuncts(a, out);
            split_conjuncts(b, out);
        }
        e => out.push(e),
    }
}

impl SpatialContext for Engine {
    fn index(&self) -> Option<Arc<SpatialIndex>> {
        self.spatial_index().ok()
    }

    fn indexed_predicates(&self) -> Option<IndexedPredicates> {
        Some(self.spatial.predicates.lock_unpoisoned().clone())
    }

    fn cancelled(&self) -> bool {
        self.is_cancelled()
    }

    fn cancel_check(&self) -> Option<tripletrail_geo::cancel::Check> {
        let token = self.cancellation.clone()?;
        Some(Arc::new(move || token.is_cancelled()))
    }

    fn query_memory(&self) -> Option<usize> {
        tripletrail_store::memory_limit()
    }

    fn non_geometry_objects(&self, predicate: &str) -> Option<usize> {
        if let Some(&n) = self.spatial.non_geometry.lock_unpoisoned().get(predicate) {
            return Some(n);
        }
        let writes = self.spatial.writes.load(Ordering::SeqCst);
        let p = NamedNodeRef::new(predicate).ok()?;
        let n = self.store.non_geometry_objects(p).ok()?;
        let mut cache = self.spatial.non_geometry.lock_unpoisoned();
        if self.spatial.writes.load(Ordering::SeqCst) == writes {
            cache.insert(predicate.to_owned(), n);
        }
        Some(n)
    }

    fn geometry(&self, literal: &oxigraph::model::Literal) -> Option<Arc<tripletrail_geo::Geom>> {
        self.store
            .geometry(literal.as_ref().into())
            .or_else(|| tripletrail_geo::parse_wkt_literal(&Term::Literal(literal.clone())))
    }

    fn sweep_join(&self) -> bool {
        self.spatial.sweep.load(Ordering::Relaxed)
    }

    fn has_predicate(&self, iri: &str) -> bool {
        self.store
            .quads_for_pattern(
                None,
                Some(oxigraph::model::NamedNodeRef::new_unchecked(iri)),
                None,
                None,
            )
            .next()
            .is_some()
    }

    fn estimate(&self, pattern: &spargebra::term::TriplePattern, all_graphs: bool) -> Option<f64> {
        use spargebra::term::{NamedNodePattern, TermPattern};
        if !self.spatial.costed.load(Ordering::Relaxed) {
            return None;
        }
        let term = |t: &TermPattern| match t {
            TermPattern::NamedNode(n) => Some(Some(Term::NamedNode(n.clone()))),
            TermPattern::Literal(l) => Some(Some(Term::Literal(l.clone()))),
            TermPattern::Variable(_) | TermPattern::BlankNode(_) => Some(None),
            // Quoted triples: not estimated.
            #[allow(unreachable_patterns)]
            _ => None,
        };
        let predicate = match &pattern.predicate {
            NamedNodePattern::NamedNode(n) => Some(n.clone()),
            NamedNodePattern::Variable(_) => None,
        };
        // Under the union default graph, the default graph the query reads is every graph
        // (#89): estimating from the real one, often empty, left every window to the FILTER.
        let n = self.estimate_triples(
            term(&pattern.subject)?.as_ref(),
            predicate.as_ref(),
            term(&pattern.object)?.as_ref(),
            all_graphs || self.union_default_graph(),
        )?;
        Some(n as f64)
    }

    fn estimate_join(
        &self,
        triples: &[spargebra::term::TriplePattern],
        all_graphs: bool,
    ) -> Option<f64> {
        if !self.spatial.costed.load(Ordering::Relaxed) {
            return None;
        }
        let Dataset::TripleTrail(store) = &self.store else {
            return None;
        };
        let snapshot = store.snapshot();
        let compiled = snapshot.compile_bgp(triples, &[])?;
        if compiled.empty {
            return Some(0.0);
        }
        let graph = if all_graphs || self.union_default_graph() {
            tripletrail_store::GraphSelector::All
        } else {
            tripletrail_store::GraphSelector::Default
        };
        Some(snapshot.estimate_rows(&compiled.triples, graph))
    }

    fn values_of(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        var: &oxigraph::sparql::Variable,
    ) -> Option<Vec<oxigraph::model::Term>> {
        self.values_in(pattern, var, None, None)
    }

    fn side_ids(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        var: &Variable,
    ) -> Option<tripletrail_spatial::IdSide> {
        let mut side = None;
        self.side_ids_each(pattern, var, usize::MAX, &mut |s| {
            side = Some(s);
            true
        })?;
        side
    }

    fn side_ids_each(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        var: &Variable,
        bytes: usize,
        each: &mut dyn FnMut(tripletrail_spatial::IdSide) -> bool,
    ) -> Option<bool> {
        let Dataset::TripleTrail(store) = &self.store else {
            return None;
        };
        // A geometry computed from the side's rows (#2438): the rows, then the geometry of each.
        if let Some(side) = computed_side::Computed::of(pattern, var) {
            // The ids of a computed geometry are read in its own side only: a call on one can't
            // be computed from them, and the rewrite writes such a chain as one call.
            if computed_side::Computed::of(&side.pattern, &side.reads).is_some() {
                return None;
            }
            let source = self.geometry_source();
            let token = self.cancellation.clone();
            let stopped: tripletrail_geo::cancel::Check =
                Arc::new(move || token.as_ref().is_some_and(CancellationToken::is_cancelled));
            let mut failed = false;
            let done = self.side_ids_each(&side.pattern, &side.reads, bytes, &mut |rows| {
                let computed = computed_side::computed(
                    rows,
                    var,
                    side.call,
                    store.snapshot(),
                    source.clone(),
                    Arc::clone(&stopped),
                );
                failed = computed.is_none();
                computed.is_some_and(&mut *each)
            })?;
            return (!failed).then_some(done);
        }
        // Under the union default graph (#784) the side reads every graph, and its rows are
        // made distinct below: a triple in several graphs is one triple of the union.
        let union = self.union_default_graph();
        // The tests of the side's own variables the rewrite put over it (#784): applied to its
        // rows when the id kernels cover them, else left to the query's FILTER, which tests
        // them anyway.
        let (pattern, tests) = match pattern {
            spargebra::algebra::GraphPattern::Filter { expr, inner } => (&**inner, Some(expr)),
            _ => (pattern, None),
        };
        // A side in one named graph (`GRAPH <g> { ... }`, #703) reads that graph. The rewrite
        // asks for sides only outside `GRAPH` and without a dataset of the query's own.
        let (pattern, named) = match pattern {
            spargebra::algebra::GraphPattern::Graph {
                name: spargebra::term::NamedNodePattern::NamedNode(n),
                inner,
            } => (&**inner, Some(n)),
            _ => (pattern, None),
        };
        let (mut triples, mut sub_select) = (Vec::new(), None);
        if !side_parts(pattern, &mut triples, &mut sub_select) {
            return None;
        }
        if let Some(sub_select) = sub_select {
            // In a named graph, the sub-select reads that graph too: not done here.
            return match named {
                None => {
                    let parts = (sub_select, &triples[..]);
                    self.side_from_sub_select(store, parts, var, tests, bytes, each)
                }
                Some(_) => None,
            };
        }
        if triples.is_empty() {
            return None;
        }
        // A graph the store doesn't hold matches nothing.
        let graph = match named {
            Some(n) => store
                .term_id(n.as_ref().into())
                .map(tripletrail_store::GraphSelector::Graph),
            None if union => Some(tripletrail_store::GraphSelector::All),
            None => Some(tripletrail_store::GraphSelector::Default),
        };
        // The side's variables, the geometry's first.
        let mut variables = Vec::new();
        side_variables(var, &triples, &mut variables);
        let snapshot = store.snapshot();
        let compiled = snapshot.compile_bgp(&triples, &variables)?;
        let width = variables.len();
        let Some(graph) = graph.filter(|_| !compiled.empty) else {
            return Some(each(tripletrail_spatial::IdSide {
                variables,
                rows: tripletrail_store::IdRows {
                    width,
                    ids: Vec::new(),
                },
                geometry: 0,
                geometries: Vec::new(),
                load: Arc::new(|_| None),
                read: Arc::new(|_| None),
            }));
        };
        let cancelled = || self.is_cancelled();
        let columns = compiled.columns.len();
        // A side whose rows take more than one id join may (33 million land-use features at
        // 1B triples) is joined in parts rather than given up on: the other ways of joining
        // evaluate it row by row, far past any timeout (#340).
        // A row and its geometry's box, about: what a part of `bytes` holds (#811).
        let per_row =
            columns * size_of::<tripletrail_store::TermId>() + tripletrail_spatial::GEOMETRY_BYTES;
        let whole = bytes == usize::MAX
            || snapshot.estimate_rows(&compiled.triples, graph) * per_row as f64 <= bytes as f64;
        let finish = |all| self.side_of(store, &snapshot, all, &variables, graph, tests);
        if whole && let Some(all) = snapshot.join_ids(&compiled.triples, columns, graph, &cancelled)
        {
            return Some(each(finish(all)?));
        }
        if cancelled() {
            return None;
        }
        // In parts: each a part of the values of the key of the side's smallest triple; with
        // no query memory, parts of the store's own size, within the id join memory (#340).
        let values = if bytes == usize::MAX {
            usize::MAX
        } else {
            (bytes / per_row).max(1)
        };
        let mut failed = false;
        let done = snapshot.join_ids_each_part(
            &compiled.triples,
            columns,
            graph,
            &cancelled,
            values,
            &mut |all| match finish(all) {
                Some(side) => each(side),
                None => {
                    failed = true;
                    false
                }
            },
        )?;
        (!failed).then_some(done)
    }

    fn table(
        &self,
        variables: &[Variable],
        rows: tripletrail_store::IdRows,
    ) -> Option<spargebra::algebra::GraphPattern> {
        table_pattern(variables, tripletrail_store::register_table(rows)?)
    }

    fn table_with_terms(
        &self,
        variables: &[Variable],
        rows: tripletrail_store::IdRows,
        terms: Vec<Term>,
    ) -> Option<spargebra::algebra::GraphPattern> {
        table_pattern(
            variables,
            tripletrail_store::register_table_with_terms(rows, terms)?,
        )
    }

    fn takes_terms(&self) -> bool {
        true
    }

    fn rows_of(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        variables: &[oxigraph::sparql::Variable],
    ) -> Option<Vec<Vec<Option<oxigraph::model::Term>>>> {
        self.rows_in(pattern, variables, None, None)
    }
}

/// The pattern that reads a registered table's columns (`predicates`) into `variables`.
fn table_pattern(
    variables: &[Variable],
    predicates: Vec<oxigraph::model::NamedNode>,
) -> Option<spargebra::algebra::GraphPattern> {
    use spargebra::term::{TermPattern, TriplePattern};
    let row = oxigraph::model::BlankNode::default();
    Some(spargebra::algebra::GraphPattern::Bgp {
        patterns: variables
            .iter()
            .zip(predicates)
            .map(|(v, p)| TriplePattern {
                subject: TermPattern::BlankNode(row.clone()),
                predicate: p.into(),
                object: v.clone().into(),
            })
            .collect(),
    })
}

/// What `tt:search` reads (#188).
struct SearchCtx<'a> {
    engine: &'a Engine,
    store: &'a tripletrail_store::Store,
    /// For [`text::SearchContext::holds`], taken on first use.
    snapshot: OnceLock<tripletrail_store::Snapshot>,
    /// What a caller limited to some graphs or rows sees (#203); `None` for the whole store.
    source: Option<text::Source>,
    /// The caller's dataset, which replaces the query's own, for the values of a query
    /// string read from the query (#188).
    dataset: Option<&'a QueryDataset>,
    /// Row rules (#202): those values read the view without what the filter hides.
    rows: Option<(&'a Arc<RowFilter>, &'a tripletrail_store::Snapshot)>,
}

impl text::SearchContext for SearchCtx<'_> {
    fn index(&self) -> Result<Arc<text::TextIndex>, Error> {
        match &self.source {
            Some(source) => self.engine.text_view(source),
            None => self.engine.text_index(),
        }
    }

    fn vectors(&self, property: &NamedNode) -> Result<Arc<vector::VectorIndex>, Error> {
        self.engine.vector_index(self.source.as_ref(), property)
    }

    fn properties(&self) -> Arc<[NamedNode]> {
        match &self.source {
            Some(source) => Arc::clone(&source.properties),
            None => self.engine.text_properties(),
        }
    }

    fn term_id(&self, term: oxigraph::model::TermRef<'_>) -> Option<tripletrail_store::TermId> {
        self.store.term_id(term)
    }

    fn holds(
        &self,
        s: tripletrail_store::TermId,
        p: tripletrail_store::TermId,
        o: tripletrail_store::TermId,
    ) -> bool {
        if let Some(source) = &self.source {
            return source.holds(s, p, o);
        }
        self.snapshot
            .get_or_init(|| self.store.snapshot())
            .quad_ids_for_pattern(
                Some(s),
                Some(p),
                Some(o),
                tripletrail_store::GraphSelector::All,
            )
            .next()
            .is_some()
    }

    fn table(
        &self,
        variables: &[Variable],
        rows: tripletrail_store::IdRows,
    ) -> Option<spargebra::algebra::GraphPattern> {
        SpatialContext::table(self.engine, variables, rows)
    }

    fn literal(&self, id: tripletrail_store::TermId) -> Option<oxigraph::model::Literal> {
        let snapshot = match &self.source {
            Some(source) => &source.snapshot,
            None => self.snapshot.get_or_init(|| self.store.snapshot()),
        };
        match snapshot.term(id) {
            Ok(oxigraph::model::Term::Literal(l)) => Some(l),
            _ => None,
        }
    }

    fn values(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        var: &Variable,
        dataset: Option<&spargebra::algebra::QueryDataset>,
    ) -> Result<Vec<Term>, Error> {
        let own = dataset.map(|d| QueryDataset::from(d.clone()));
        let values = self
            .engine
            .values_in(pattern, var, self.dataset.or(own.as_ref()), self.rows)
            .ok_or_else(|| {
                Error::Request(format!(
                    "the values of the query string ?{} could not be read",
                    var.as_str()
                ))
            });
        self.engine.check_cancelled()?;
        values
    }
}

/// The spatial rewrite's view of the engine for a caller who may read some graphs only
/// (#203): the index holds only the geometries of those graphs, and the rewrite's own
/// queries are evaluated on the caller's dataset. Estimates come from the whole store: they
/// only steer the plan.
struct Scoped<'a> {
    engine: &'a Engine,
    /// The dataset its own queries read (as the default graph is read without).
    dataset: Option<&'a QueryDataset>,
    /// Makes the index, when the rewrite asks for it: a query without a spatial filter does
    /// not pay for finding the view (#708).
    index: &'a (dyn Fn() -> Option<Arc<SpatialIndex>> + Sync),
    /// Row rules (#202): its own queries read this view, without what the filter hides.
    rows: Option<(&'a Arc<RowFilter>, &'a tripletrail_store::Snapshot)>,
}

impl SpatialContext for Scoped<'_> {
    fn index(&self) -> Option<Arc<SpatialIndex>> {
        (self.index)()
    }

    fn has_predicate(&self, iri: &str) -> bool {
        self.engine.has_predicate(iri)
    }

    fn values_of(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        var: &Variable,
    ) -> Option<Vec<Term>> {
        self.engine.values_in(pattern, var, self.dataset, self.rows)
    }

    fn rows_of(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        variables: &[Variable],
    ) -> Option<Vec<Vec<Option<Term>>>> {
        self.engine
            .rows_in(pattern, variables, self.dataset, self.rows)
    }

    // `side_ids` is left out: it reads the store's default graph directly.

    fn table(
        &self,
        variables: &[Variable],
        rows: tripletrail_store::IdRows,
    ) -> Option<spargebra::algebra::GraphPattern> {
        self.engine.table(variables, rows)
    }

    fn estimate(&self, pattern: &spargebra::term::TriplePattern, all_graphs: bool) -> Option<f64> {
        self.engine.estimate(pattern, all_graphs)
    }

    fn estimate_join(
        &self,
        triples: &[spargebra::term::TriplePattern],
        all_graphs: bool,
    ) -> Option<f64> {
        self.engine.estimate_join(triples, all_graphs)
    }

    fn sweep_join(&self) -> bool {
        self.engine.sweep_join()
    }

    fn geometry(&self, literal: &oxigraph::model::Literal) -> Option<Arc<tripletrail_geo::Geom>> {
        self.engine.geometry(literal)
    }

    fn cancelled(&self) -> bool {
        self.engine.is_cancelled()
    }

    fn cancel_check(&self) -> Option<tripletrail_geo::cancel::Check> {
        self.engine.cancel_check()
    }

    fn query_memory(&self) -> Option<usize> {
        self.engine.query_memory()
    }
}

/// Whether a query, or the dataset it is evaluated on, names the stored default graph
/// ([`tripletrail_store::STORED_DEFAULT_GRAPH`], #706): in `FROM`, `FROM NAMED`, the protocol's
/// dataset, `GRAPH`, or as a constant of `VALUES` or an expression, which a `GRAPH ?g` may be
/// bound to. A name computed at run time (`IRI(…)`) is not seen.
fn names_stored_default_graph(query: &spargebra::Query, dataset: Option<&QueryDataset>) -> bool {
    use tripletrail_store::STORED_DEFAULT_GRAPH as URN;
    let in_dataset = dataset.is_some_and(|d| {
        d.default_graph_graphs().is_some_and(|l| {
            l.iter()
                .any(|g| matches!(g, GraphName::NamedNode(n) if n.as_str() == URN))
        }) || d.available_named_graphs().is_some_and(|l| {
            l.iter()
                .any(|g| matches!(g, NamedOrBlankNode::NamedNode(n) if n.as_str() == URN))
        })
    });
    let (own, pattern) = match query {
        spargebra::Query::Select {
            dataset, pattern, ..
        }
        | spargebra::Query::Construct {
            dataset, pattern, ..
        }
        | spargebra::Query::Describe {
            dataset, pattern, ..
        }
        | spargebra::Query::Ask {
            dataset, pattern, ..
        } => (dataset, pattern),
    };
    let in_own = own.as_ref().is_some_and(|d| {
        d.default
            .iter()
            .chain(d.named.iter().flatten())
            .any(|n| n.as_str() == URN)
    });
    in_dataset || in_own || graph_use::graph_use(pattern, URN).names
}

/// Whether a query names its own dataset (`FROM` / `FROM NAMED`).
fn has_own_dataset(query: &spargebra::Query) -> bool {
    match query {
        spargebra::Query::Select { dataset, .. }
        | spargebra::Query::Construct { dataset, .. }
        | spargebra::Query::Describe { dataset, .. }
        | spargebra::Query::Ask { dataset, .. } => dataset.is_some(),
    }
}

/// `s` as a JSON string literal.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Adds the geometry's variable `var` and those the triples name to `variables`, once each.
fn side_variables(
    var: &Variable,
    triples: &[spargebra::term::TriplePattern],
    variables: &mut Vec<Variable>,
) {
    use spargebra::term::{NamedNodePattern, TermPattern};
    let mut add = |v: &Variable| {
        if !variables.contains(v) {
            variables.push(v.clone());
        }
    };
    add(var);
    for t in triples {
        for p in [&t.subject, &t.object] {
            if let TermPattern::Variable(v) = p {
                add(v);
            }
        }
        if let NamedNodePattern::Variable(v) = &t.predicate {
            add(v);
        }
    }
}

/// The triples of a pattern made of basic graph patterns and joins, into `triples`, and the
/// one sub-select among them; `false` for anything else.
fn side_parts<'p>(
    p: &'p spargebra::algebra::GraphPattern,
    triples: &mut Vec<spargebra::term::TriplePattern>,
    sub_select: &mut Option<&'p spargebra::algebra::GraphPattern>,
) -> bool {
    use spargebra::algebra::GraphPattern as G;
    match p {
        G::Join { left, right } => {
            side_parts(left, triples, sub_select) && side_parts(right, triples, sub_select)
        }
        G::Bgp { patterns } => {
            triples.extend(patterns.iter().cloned());
            true
        }
        p if tripletrail_spatial::is_sub_select(p) => sub_select.replace(p).is_none(),
        _ => false,
    }
}

/// SERVICE calls to IRIs without their own handler: Facade-X (`x-sparql-anything:`) and remote
/// SPARQL endpoints, each when enabled.
struct Services {
    fx: Option<FxService>,
    #[cfg(feature = "remote-service")]
    remote: Option<remote::RemoteService>,
    /// The calls end with the query.
    cancellation: Option<CancellationToken>,
}

/// A SERVICE call that failed.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct ServiceError(
    String,
    /// The server made no call: it is too busy.
    #[source]
    Option<spareval::ServiceRefused>,
);

impl From<String> for ServiceError {
    fn from(message: String) -> Self {
        Self(message, None)
    }
}

/// A built-in service, called with the tables of the query it was made for.
struct WithTables<S>(S, tripletrail_store::HeldTables);

impl<S: oxigraph::sparql::ServiceHandler> oxigraph::sparql::ServiceHandler for WithTables<S> {
    type Error = S::Error;

    fn handle(
        &self,
        pattern: &spargebra::algebra::GraphPattern,
        base_iri: Option<&oxiri::Iri<String>>,
    ) -> Result<oxigraph::sparql::QuerySolutionIter<'static>, S::Error> {
        self.1.scope(|| self.0.handle(pattern, base_iri))
    }
}

impl oxigraph::sparql::DefaultServiceHandler for Services {
    type Error = ServiceError;

    fn handle(
        &self,
        service_name: &NamedNode,
        pattern: &spargebra::algebra::GraphPattern,
        base_iri: Option<&oxiri::Iri<String>>,
    ) -> Result<oxigraph::sparql::QuerySolutionIter<'static>, ServiceError> {
        use tripletrail_geo::cancel;

        let control = self.cancellation.clone().map(|token| {
            let stopped: cancel::Check = Arc::new(move || token.is_cancelled());
            cancel::Control::new(stopped)
        });
        cancel::scope(control, || self.call(service_name, pattern, base_iri))
    }
}

impl Services {
    fn call(
        &self,
        service_name: &NamedNode,
        pattern: &spargebra::algebra::GraphPattern,
        base_iri: Option<&oxiri::Iri<String>>,
    ) -> Result<oxigraph::sparql::QuerySolutionIter<'static>, ServiceError> {
        let name = service_name.as_str();
        if let Some(fx) = &self.fx
            && name.starts_with(tripletrail_fx::SCHEME)
        {
            return oxigraph::sparql::DefaultServiceHandler::handle(
                fx,
                service_name,
                pattern,
                base_iri,
            )
            .map_err(|e| e.to_string().into());
        }
        #[cfg(feature = "remote-service")]
        if let Some(remote) = &self.remote {
            return remote.call(name, pattern, base_iri).map_err(|e| match e {
                remote::RemoteError::Busy(refused) => {
                    ServiceError(refused.to_string(), Some(refused))
                }
                remote::RemoteError::Failed(message) => message.into(),
            });
        }
        Err(ServiceError::from(
            if name.starts_with(tripletrail_fx::SCHEME) {
                format!("SERVICE <{name}>: Facade-X calls are not enabled here")
            } else {
                let message = blocked::not_listed(name);
                tripletrail_geo::blocked_call(&message);
                message
            },
        ))
    }
}

/// How a regime is named in messages and settings: `rdfs` or `owl-rl`.
pub fn regime_name(regime: tripletrail_store::entail::Regime) -> &'static str {
    match regime {
        tripletrail_store::entail::Regime::Rdfs => "rdfs",
        tripletrail_store::entail::Regime::OwlRl => "owl-rl",
    }
}

thread_local! {
    /// The writes counted by [`counting_changes`] on this thread, by graph; `None` inside
    /// once a write was made that is not counted.
    static COUNTED: std::cell::RefCell<Option<Option<Vec<GraphChanges>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `f` and says what the writes it made on this thread did to each graph: the quads
/// added and removed (net, as [`tripletrail_store::Changes`] has them), in the order the graphs
/// were first written. `None` when `f` made a write that is not counted: a bulk load
/// ([`Engine::load`], [`Engine::load_quads`]), a single [`Engine::insert`] or
/// [`Engine::remove`], a write to another store than tripletrail's, or one to the store itself
/// followed by [`Engine::invalidate`]. For the audit log (#207): counting costs a pass over
/// the changes, so it is done only here.
pub fn counting_changes<T>(f: impl FnOnce() -> T) -> (T, Option<Vec<GraphChanges>>) {
    let outer = COUNTED.with(|c| c.borrow_mut().replace(Some(Vec::new())));
    let result = f();
    let counted = COUNTED.with(|c| {
        let mut c = c.borrow_mut();
        let mine = c.take().flatten();
        // A count around this one sees these writes too.
        *c = outer.map(|o| match (o, &mine) {
            (Some(mut o), Some(m)) => {
                merge_counts(&mut o, m);
                Some(o)
            }
            _ => None,
        });
        mine
    });
    (result, counted)
}

/// Adds (`true`) or removes (`false`) each quad of `changes` in the transaction `t`, in order.
fn apply_changes(
    t: &mut tripletrail_store::Transaction<'_>,
    changes: impl IntoIterator<Item = Result<(bool, Quad), tripletrail_store::StoreError>>,
) -> Result<(), tripletrail_store::StoreError> {
    for change in changes {
        let (insert, quad) = change?;
        if insert {
            t.insert(quad.as_ref());
        } else {
            t.remove(quad.as_ref());
        }
    }
    Ok(())
}

fn count_changes(changes: &tripletrail_store::Changes) {
    COUNTED.with(|c| {
        if let Some(Some(counted)) = c.borrow_mut().as_mut() {
            merge_counts(counted, &changes.per_graph());
        }
    });
}

/// A write [`counting_changes`] cannot count was made.
fn not_counted() {
    COUNTED.with(|c| {
        if let Some(counted) = c.borrow_mut().as_mut() {
            *counted = None;
        }
    });
}

fn merge_counts(into: &mut Vec<GraphChanges>, more: &[GraphChanges]) {
    if into.is_empty() {
        into.extend_from_slice(more);
        return;
    }
    let mut at: HashMap<GraphName, usize> = into
        .iter()
        .enumerate()
        .map(|(i, g)| (g.graph.clone(), i))
        .collect();
    for m in more {
        match at.get(&m.graph) {
            Some(&i) => {
                into[i].added += m.added;
                into[i].removed += m.removed;
            }
            None => {
                at.insert(m.graph.clone(), into.len());
                into.push(m.clone());
            }
        }
    }
}

/// Whether every object of a predicate is surely an IRI or a blank node in `snapshot` (a
/// predicate it does not hold has none), for [`equality`].
fn resources(snapshot: &Snapshot) -> impl Fn(&NamedNode) -> bool + '_ {
    move |p: &NamedNode| {
        // A column of a table the spatial rewrite made holds any term (#1479).
        if tripletrail_store::is_table_column(p.as_str()) {
            return false;
        }
        match snapshot.term_id(p.as_ref().into()) {
            None => true,
            Some(id) => snapshot.objects_are_resources(id) == Some(true),
        }
    }
}

/// The 64-bit FNV-1a hash of `s`: a stable file name for an IRI.
fn fnv64(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The queue of the writes that go on while an index is built, taken away when the build ends.
struct Queued<'a>(&'a SpatialState);

impl<'a> Queued<'a> {
    /// Under the lock of the index.
    fn new(state: &'a SpatialState, at: Option<u64>) -> Self {
        *state.queue.lock_unpoisoned() = Some(index_writes::Queue::new(at));
        Self(state)
    }
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        *self.0.queue.lock_unpoisoned() = None;
    }
}

/// Moves `at` (`SpatialState::indexed_at`) to the commit `generation` an index was just
/// brought up to: it holds that commit's quads if it held the previous commit's (or already
/// holds this one's); otherwise, or with no generation, that is not known (`u64::MAX`). Under
/// the index lock.
fn next_indexed_at(at: &AtomicU64, generation: Option<u64>) {
    let now = at.load(Ordering::SeqCst);
    let next = match generation {
        Some(g) if now == g || now.checked_add(1) == Some(g) => g,
        _ => u64::MAX,
    };
    at.store(next, Ordering::SeqCst);
}

#[cfg(test)]
mod rows_index_tests {
    use super::*;
    use oxigraph::model::Literal;

    fn wkt(subject: &str, point: &str) -> Quad {
        Quad::new(
            NamedNode::new_unchecked(subject),
            NamedNode::new_unchecked("http://www.opengis.net/ont/geosparql#asWKT"),
            Literal::new_typed_literal(
                point,
                NamedNode::new_unchecked("http://www.opengis.net/ont/geosparql#wktLiteral"),
            ),
            GraphName::DefaultGraph,
        )
    }

    fn engine() -> Engine {
        let engine = Engine::new_tripletrail();
        for q in [
            wkt("urn:hidden", "POINT(1 1)"),
            wkt("urn:shown", "POINT(2 2)"),
            wkt("urn:shown", "POINT(5 5)"),
            wkt("urn:shared", "POINT(3 3)"),
            wkt("urn:hidden", "POINT(3 3)"),
        ] {
            engine.insert(&q).unwrap();
        }
        engine
    }

    fn store(engine: &Engine) -> &tripletrail_store::Store {
        let Dataset::TripleTrail(store) = &engine.store else {
            unreachable!()
        };
        store
    }

    /// How many geometries a view of the index for `rows` on `snapshot` holds, and how many
    /// the check of each literal against the snapshot keeps.
    fn sizes(
        engine: &Engine,
        rows: &Arc<RowFilter>,
        snapshot: &tripletrail_store::Snapshot,
    ) -> (usize, usize, bool) {
        let filtered = snapshot.clone().with_rows(Some(Arc::clone(rows)));
        let index = engine.spatial_index().unwrap();
        let view = engine.rows_index(None, rows, &filtered).unwrap();
        let checked = index.retain(&|_, literal| {
            filtered
                .quads_for_pattern(None, None, Some(literal.as_ref().into()), None)
                .next()
                .is_some()
        });
        (
            view.stats().geometries,
            checked.stats().geometries,
            Arc::ptr_eq(&view, &index),
        )
    }

    fn hiding(engine: &Engine, subject: &str) -> Arc<RowFilter> {
        Arc::new(
            engine
                .row_filter(&[NamedNode::new_unchecked(subject).into()], true, &[], &[])
                .unwrap(),
        )
    }

    /// The view of the index under row rules (#925) holds what the check of each literal
    /// keeps: with the index of the snapshot's data, one write ahead of it and one behind.
    #[test]
    fn a_row_view_of_the_index_is_the_snapshot_s_however_far_the_index_is() {
        let engine = engine();
        let rows = hiding(&engine, "urn:hidden");
        let before = store(&engine).snapshot();
        // Same data: POINT(1 1) is lost, POINT(3 3) is shown through urn:shared.
        let (view, checked, _) = sizes(&engine, &rows, &before);
        assert_eq!((view, checked), (3, 3));
        // The index a write ahead of the snapshot: the new point is not the snapshot's.
        engine.insert(&wkt("urn:new", "POINT(7 7)")).unwrap();
        let (view, checked, _) = sizes(&engine, &rows, &before);
        assert_eq!((view, checked), (3, 3));
        // The index a write behind the snapshot: a removal it has not been patched for.
        store(&engine)
            .remove(&wkt("urn:shown", "POINT(5 5)"))
            .unwrap();
        let after = store(&engine).snapshot();
        let (view, checked, _) = sizes(&engine, &rows, &after);
        assert_eq!((view, checked), (3, 3));
    }

    /// Nothing lost shares the index itself; a filter that hides a whole predicate checks
    /// each literal.
    #[test]
    fn a_row_view_that_loses_nothing_is_the_index_and_a_hidden_predicate_checks_each() {
        let engine = engine();
        // A subject with no geometry of its own.
        engine
            .insert(&Quad::new(
                NamedNode::new_unchecked("urn:plain"),
                NamedNode::new_unchecked("urn:p"),
                Literal::from(1),
                GraphName::DefaultGraph,
            ))
            .unwrap();
        let rows = hiding(&engine, "urn:plain");
        let (view, checked, shared) = sizes(&engine, &rows, &store(&engine).snapshot());
        assert_eq!((view, checked, shared), (4, 4, true));
        let predicate = Arc::new(
            engine
                .row_filter(
                    &[],
                    false,
                    &[NamedNode::new_unchecked(
                        "http://www.opengis.net/ont/geosparql#asWKT",
                    )],
                    &[],
                )
                .unwrap(),
        );
        let (view, checked, shared) = sizes(&engine, &predicate, &store(&engine).snapshot());
        assert_eq!((view, checked, shared), (0, 0, false));
    }
}

#[cfg(test)]
mod background_index_tests {
    use super::*;
    use oxigraph::model::Literal;

    fn ready_within(engine: &Engine, wait: Duration) -> bool {
        let until = std::time::Instant::now() + wait;
        while std::time::Instant::now() < until {
            if engine.spatial_index_ready() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        engine.spatial_index_ready()
    }

    /// Whether a thread that builds the index again comes, or ends, within a minute: on a busy
    /// machine it may take a while (#2161).
    fn retrying_is(engine: &Engine, expected: bool) -> bool {
        let until = std::time::Instant::now() + Duration::from_secs(60);
        while engine.spatial.retrying.load(Ordering::SeqCst) != expected {
            if std::time::Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    /// #1082: after the last write of a load, a warm engine's background build that fails is
    /// tried again, so the index comes back without a spatial query asking for it.
    #[test]
    fn a_failed_background_build_is_tried_again() {
        let engine = Engine::new_tripletrail();
        engine.warm_up();
        assert!(ready_within(&engine, Duration::from_secs(10)));
        engine.spatial.failing_builds.store(3, Ordering::SeqCst);
        // A bulk load drops the index; the background build that follows fails 3 times.
        engine
            .load(
                oxigraph::io::RdfFormat::NTriples,
                "<urn:a> <http://www.opengis.net/ont/geosparql#asWKT> \"POINT(1 1)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .\n"
                    .as_bytes(),
            )
            .unwrap();
        assert!(
            ready_within(&engine, Duration::from_secs(10)),
            "the index is built again after the failed builds"
        );
        assert_eq!(engine.spatial.failing_builds.load(Ordering::SeqCst), 0);
    }

    /// An engine with `n` points `<urn:p{i}>` at longitude `i / 1000`.
    fn points(engine: &Engine, from: usize, to: usize) {
        let quads = (from..to).map(|i| point(i, &format!("POINT({} 1)", i as f64 / 1000.0)));
        engine.load_quads(quads).unwrap();
    }

    fn point(i: usize, wkt: &str) -> Quad {
        const GEO: &str = "http://www.opengis.net/ont/geosparql#";
        Quad::new(
            NamedNode::new_unchecked(format!("urn:p{i}")),
            NamedNode::new_unchecked(format!("{GEO}asWKT")),
            Literal::new_typed_literal(wkt, NamedNode::new_unchecked(format!("{GEO}wktLiteral"))),
            GraphName::DefaultGraph,
        )
    }

    /// Runs `writes` once, while the next index is built.
    fn during_build(engine: &Engine, writes: impl Fn(&Engine) + Send + Sync + 'static) {
        let once = std::sync::Once::new();
        *engine.spatial.during_build.lock_unpoisoned() =
            Some(Box::new(move |e: &Engine| once.call_once(|| writes(e))));
    }

    /// The kept index holds what one built from the store now would.
    fn assert_up_to_date(engine: &Engine) {
        let kept = engine
            .spatial
            .index
            .lock_unpoisoned()
            .clone()
            .expect("kept");
        let fresh = SpatialIndex::build(&engine.store).unwrap();
        let of = |i: &SpatialIndex| (i.stats().geometries, i.stats().skipped);
        assert_eq!(of(&kept), of(&fresh));
        if let Dataset::TripleTrail(store) = &engine.store {
            let at = engine.spatial.indexed_at.load(Ordering::SeqCst);
            assert!(at == store.generation() || at == u64::MAX, "{at}");
        }
        let count = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
            PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
            SELECT ?s { ?s geo:asWKT ?w FILTER(geof:sfWithin(?w,
            \"POLYGON((-1 0, 0.0205 0, 0.0205 2, -1 2, -1 0))\"^^geo:wktLiteral)) }";
        let rows = |e: &Engine| match e.query(count).unwrap() {
            QueryResults::Solutions(s) => {
                let mut rows: Vec<_> = s.map(|r| r.unwrap()["s"].to_string()).collect();
                rows.sort();
                rows
            }
            _ => unreachable!(),
        };
        let found = rows(engine);
        assert!(!found.is_empty());
        engine.set_spatial_rewrite(false);
        assert_eq!(found, rows(engine));
        engine.set_spatial_rewrite(true);
    }

    /// #2434: writes that go on while the index is built are applied to it, and it is kept.
    #[test]
    fn a_build_that_writes_overtook_is_kept() {
        for engine in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()] {
            points(&engine, 0, 50);
            let tripletrail = matches!(engine.store, Dataset::TripleTrail(_));
            during_build(&engine, move |e| {
                e.insert(&point(100, "POINT(0.0055 1)")).unwrap();
                // Added and removed again, and one of the first ones removed.
                e.insert(&point(101, "POINT(0.0065 1)")).unwrap();
                e.remove(&point(101, "POINT(0.0065 1)")).unwrap();
                e.remove(&point(3, "POINT(0.003 1)")).unwrap();
                e.insert(&point(102, "POINT EMPTY")).unwrap();
                if tripletrail {
                    // No geometry: the index has nothing to do, but holds this commit too.
                    e.update("INSERT DATA { <urn:a> <urn:b> 1 . <urn:c> <http://www.opengis.net/ont/geosparql#asWKT> 5 }")
                        .unwrap();
                    e.update("INSERT DATA { <urn:a> <urn:b> 2 }").unwrap();
                }
            });
            engine.spatial_index().unwrap();
            assert!(engine.spatial_index_ready());
            assert_up_to_date(&engine);
            assert!(engine.spatial.queue.lock_unpoisoned().is_none());
            // Writes after it patch the index that is kept.
            engine.insert(&point(103, "POINT(0.0075 1)")).unwrap();
            assert_up_to_date(&engine);
        }
    }

    /// Many changes are applied while writes still go on, then the last ones.
    #[test]
    fn a_build_catches_up_with_many_writes() {
        let engine = Engine::new_tripletrail();
        points(&engine, 0, 50);
        during_build(&engine, |e| {
            points(e, 50, 2000);
            points(e, 2000, 4000);
            // Loaded and removed again, and removed and loaded again.
            e.update("DELETE WHERE { <urn:p3999> ?p ?o }").unwrap();
            e.update("DELETE WHERE { <urn:p20> ?p ?o }").unwrap();
            points(e, 20, 21);
            e.update("DELETE WHERE { <urn:p7> ?p ?o }").unwrap();
        });
        engine.spatial_index().unwrap();
        assert!(engine.spatial_index_ready());
        assert_up_to_date(&engine);
    }

    /// A write that drops the index makes a build of no use: it is made again.
    #[test]
    fn a_build_overtaken_by_a_drop_is_made_again() {
        let engine = Engine::new_tripletrail();
        points(&engine, 0, 50);
        let Dataset::TripleTrail(store) = &engine.store else {
            unreachable!()
        };
        let store = store.clone();
        during_build(&engine, move |e| {
            store
                .transaction(|t| {
                    t.insert(&point(200, "POINT(0.0055 1)"));
                    Ok::<_, tripletrail_store::StoreError>(())
                })
                .unwrap();
            e.invalidate();
        });
        engine.spatial_index().unwrap();
        assert!(engine.spatial_index_ready());
        assert_up_to_date(&engine);
    }

    /// An index is kept while one client writes without a pause (#2434): before, no build was.
    #[test]
    fn an_index_is_ready_under_steady_writes() {
        let engine = Engine::new_tripletrail();
        points(&engine, 0, 20_000);
        engine.invalidate();
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (engine, stop) = (engine.clone(), Arc::clone(&stop));
            std::thread::spawn(move || {
                let mut i = 100_000;
                while !stop.load(Ordering::Relaxed) {
                    engine
                        .insert(&point(i, &format!("POINT({} 1)", (i % 40) as f64 / 1000.0)))
                        .unwrap();
                    i += 1;
                }
                i - 100_000
            })
        };
        engine.warm_up();
        let ready = ready_within(&engine, Duration::from_secs(30));
        stop.store(true, Ordering::Relaxed);
        assert!(writer.join().unwrap() > 0);
        assert!(ready);
        assert!(!engine.spatial.retrying.load(Ordering::SeqCst), "one build");
        assert_up_to_date(&engine);
    }

    /// #1999: an index in use, or being patched by a write, is still built.
    #[test]
    fn an_index_whose_lock_is_held_is_ready() {
        let engine = Engine::new_tripletrail();
        assert!(!engine.spatial_index_ready(), "not built yet");
        engine.spatial_index().unwrap();
        let held = engine.spatial.index.lock_unpoisoned();
        assert!(engine.spatial_index_ready());
        drop(held);
        engine.invalidate();
        assert!(!engine.spatial_index_ready(), "dropped, and not warm");
    }

    /// Writes while builds keep failing leave one thread retrying, and it ends with the
    /// engine: a closed dataset is released.
    #[test]
    fn one_retrying_build_that_ends_with_the_engine() {
        let engine = Engine::new_tripletrail();
        engine.warm_up();
        assert!(ready_within(&engine, Duration::from_secs(10)));
        engine
            .spatial
            .failing_builds
            .store(usize::MAX, Ordering::SeqCst);
        for _ in 0..5 {
            engine.invalidate();
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(retrying_is(&engine, true), "a failed build is tried again");
        let spatial = Arc::downgrade(&engine.spatial);
        drop(engine);
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while spatial.strong_count() > 0 && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            spatial.strong_count(),
            0,
            "the retrying thread let the engine go"
        );
    }

    /// A memory quota's eviction is not undone by a build waiting to try again.
    #[test]
    fn an_eviction_stops_the_retries() {
        let engine = Engine::new_tripletrail();
        engine.warm_up();
        assert!(ready_within(&engine, Duration::from_secs(10)));
        engine
            .spatial
            .failing_builds
            .store(usize::MAX, Ordering::SeqCst);
        engine.invalidate();
        assert!(retrying_is(&engine, true), "a failed build is tried again");
        engine.spatial.evictions.fetch_add(1, Ordering::SeqCst);
        engine.spatial.failing_builds.store(0, Ordering::SeqCst);
        assert!(retrying_is(&engine, false), "the retries end");
        assert!(!engine.spatial_index_ready());
    }
}

#[cfg(test)]
mod counting_tests {
    use super::*;

    #[test]
    fn writes_are_counted_by_graph_and_nested_counts_see_them() {
        let engine = Engine::new_tripletrail();
        engine
            .update(
                "INSERT DATA { <urn:a> <urn:b> <urn:c> . GRAPH <urn:g> { <urn:a> <urn:b> 1, 2 } }",
            )
            .unwrap();
        // Not counted: no count around it.
        let ((), outer) = counting_changes(|| {
            let ((), inner) = counting_changes(|| {
                engine
                    .update(
                        "DELETE DATA { GRAPH <urn:g> { <urn:a> <urn:b> 1 } } ; \
                         INSERT DATA { GRAPH <urn:h> { <urn:a> <urn:b> 3 } }",
                    )
                    .unwrap();
            });
            let g = |name: &str| GraphName::from(NamedNode::new_unchecked(name));
            assert_eq!(
                inner.unwrap(),
                vec![
                    GraphChanges {
                        graph: g("urn:g"),
                        added: 0,
                        removed: 1
                    },
                    GraphChanges {
                        graph: g("urn:h"),
                        added: 1,
                        removed: 0
                    },
                ]
            );
            // An insert of what is there changes nothing.
            engine
                .update("INSERT DATA { <urn:a> <urn:b> <urn:c> . <urn:x> <urn:y> <urn:z> }")
                .unwrap();
        });
        let outer = outer.unwrap();
        assert_eq!(outer.len(), 3, "{outer:?}");
        assert_eq!(
            outer[2],
            GraphChanges {
                graph: GraphName::DefaultGraph,
                added: 1,
                removed: 0
            }
        );
    }

    #[test]
    fn a_write_that_is_not_counted_says_so() {
        let engine = Engine::new_tripletrail();
        let ((), outer) = counting_changes(|| {
            let ((), inner) = counting_changes(|| {
                engine
                    .load(
                        oxigraph::io::RdfFormat::NTriples,
                        &b"<urn:a> <urn:b> <urn:c> .\n"[..],
                    )
                    .unwrap();
            });
            assert_eq!(inner, None);
        });
        assert_eq!(outer, None);
        let quad = Quad::new(
            NamedNode::new_unchecked("urn:a"),
            NamedNode::new_unchecked("urn:b"),
            NamedNode::new_unchecked("urn:d"),
            GraphName::DefaultGraph,
        );
        assert_eq!(counting_changes(|| engine.insert(&quad).unwrap()).1, None);
        assert_eq!(
            counting_changes(|| engine.load_quads([quad.clone()]).unwrap()).1,
            None
        );
        // A count that wrote nothing is counted, and empty.
        assert_eq!(counting_changes(|| ()).1, Some(Vec::new()));
    }
}
