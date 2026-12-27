use crate::held::{self, Ended, HeldRows};
use crate::network::{
    BuildStats, Constrained, Grades, Network, NetworkCache, Renewed, edge_key, number,
    predicates_read,
};
use crate::request::{EdgeSource, PgrFunction, ROUTE_STAGED, Request, written};
use crate::shapes::Blocked;
use crate::tables::{self, Row, Rows, View, go_on};
use crate::{PGR, PGR_SERVICE, RAIL, TT, bound, geometry, local_name, shapes, time, topology};
use geo::Coord;
use oxigraph::model::{GraphName, Literal, NamedNode, Term};
use oxigraph::sparql::{
    CancellationToken, QueryDataset, QueryEvaluationError, QueryResults, QuerySolution,
    QuerySolutionIter, ServiceHandler, SparqlEvaluator, Variable,
};
use oxiri::Iri;
use spargebra::algebra::GraphPattern;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tripletrail_geo::sync::LockUnpoisoned;
use tripletrail_geo::{Crs, EmptyCall};
use tripletrail_routing::cancel;
use tripletrail_routing::{
    Alternatives, Cch, CchSpace, CostMatrix, Graph, Handover, Heuristic, InternedGraph, Path,
    Period, Restriction, Restrictions, SearchSpace, ShortestTree, TimeTable, alternative_routes,
    astar, bd_dijkstra, bellman_ford, binary_bfs, cch_dijkstra, chinese_postman, circuits,
    connected_components, cut_vertices_and_edges, dag_shortest_paths, dijkstra, dijkstra_between,
    dijkstra_nearest, driving_distance, driving_distance_equicost, edge_disjoint_paths,
    edward_moore, fewest_left_out, ksp, minimum_spanning_forest, staged_routes, strong_components,
    td_dijkstra, trsp, trsp_avoiding, turn_restricted_path,
};
use tripletrail_store::{Dataset, RowView, SubSelects};

#[derive(Debug, thiserror::Error)]
pub enum PgrError {
    #[error("pgr: {0}")]
    Request(String),
    #[error("pgr: edge query failed: {0}")]
    EdgeQuery(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The query's cancellation token was cancelled (a timeout) while the function ran.
    #[error("pgr: the query was cancelled")]
    Cancelled,
    /// What the function found takes more memory than the query may use.
    #[error(
        "pgr: the answer of the function needs more memory than its limit of {0} bytes (the query memory): \
         ask for fewer vertices or paths, or for a part of the network"
    )]
    Memory(usize),
}

/// The cache key of an edge sub-select: its algebra, with its blank nodes renamed `[b0]`, `[b1]`,
/// ... in the order they first appear (#700). Each blank node, written as `[ ... ]` or made for
/// the middle of a sequence path such as `ex:vendor/ex:country`, gets a fresh random name at
/// every parse: `_:` and hex digits, or, once the evaluator hands the SERVICE pattern over, a
/// variable of up to 32 hex digits. With those names the key would differ at every call and the
/// network would never be found again. Renaming them in order of appearance (to names no query
/// can write) keeps two keys equal exactly when the edge sets are the same up to those names.
fn edge_set_key(pattern: &GraphPattern) -> String {
    let text = pattern.to_string();
    let mut out = String::with_capacity(text.len());
    let mut names: Vec<&str> = Vec::new();
    let mut rest = text.as_str();
    while let Some(c) = rest.chars().next() {
        if let Some((name, end)) = blank_node(rest) {
            let n = match names.iter().position(|&m| m == name) {
                Some(n) => n,
                None => {
                    names.push(name);
                    names.len() - 1
                }
            };
            out.push_str(&format!("[b{n}]"));
            rest = &rest[end..];
            continue;
        }
        match c {
            // An IRI's text is copied as it is (an IRI holds no space, unlike a `<` comparison).
            '<' if rest[1..]
                .find(|d: char| d == '>' || d.is_whitespace())
                .is_some_and(|i| rest[1 + i..].starts_with('>')) =>
            {
                let end = rest.find('>').map_or(rest.len(), |i| i + 1);
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            }
            // So is a literal's, whatever it holds.
            '"' => {
                let mut end = rest.len();
                let mut escaped = false;
                for (i, d) in rest.char_indices().skip(1) {
                    if escaped {
                        escaped = false;
                    } else if d == '\\' {
                        escaped = true;
                    } else if d == '"' {
                        end = i + 1;
                        break;
                    }
                }
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            }
            _ => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// The name of the blank node `text` starts with, and where it ends: `_:` and any name, or a
/// variable named by up to 32 hex digits (24 at least), as the evaluator names a blank node it
/// turns into one.
fn blank_node(text: &str) -> Option<(&str, usize)> {
    let name_end = |from: usize| {
        text[from..]
            .find(|d: char| !(d.is_alphanumeric() || d == '_' || d == '-'))
            .map_or(text.len(), |i| i + from)
    };
    if text.starts_with("_:") {
        let end = name_end(2);
        return Some((&text[2..end], end));
    }
    let end = name_end(1);
    let name = text.strip_prefix('?')?.get(..end - 1)?;
    // A random 128-bit number in hex, without its leading zeros: 32 digits but for 1 in 16.
    ((24..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some((name, end))
}

/// A part of the request that `Request::parse` checks is there: an error, not a panic, if a
/// caller got here without it.
pub(crate) fn required<T>(value: Option<T>, what: &str) -> Result<T, PgrError> {
    value.ok_or_else(|| PgrError::Request(format!("{what} is missing")))
}

/// Timings of the last routing call, for benchmarks and EXPLAIN-style diagnostics.
#[derive(Debug, Clone, Copy, Default)]
pub struct QueryStats {
    /// The network came from the cache (edge query and build skipped).
    pub cache_hit: bool,
    /// Build timings of the network used (those of the original build on a cache hit).
    pub build: BuildStats,
    /// Building the contraction hierarchy (zero when not used or already built).
    pub contraction: Duration,
    /// Applying `tt:constraint`, `tt:shapes` or `tt:vehicle`: evaluating the constraint or
    /// validating the focus nodes, filtering the graph (and customizing the hierarchy for
    /// it); zero when cached.
    pub constraint: Duration,
    /// How many compatibility rules were checked one by one for it: those whose results the
    /// network did not have yet (#944).
    pub rules_checked: usize,
    /// Shortest-path search time.
    pub search: Duration,
    pub result_rows: usize,
}

type EvaluatorFactory = Arc<dyn Fn() -> SparqlEvaluator + Send + Sync>;

/// The `SERVICE <http://w3id.org/tripletrail/pgr>` handler.
#[derive(Clone)]
pub struct PgrService {
    store: Dataset,
    cache: Arc<NetworkCache>,
    evaluator: EvaluatorFactory,
    stats: Arc<Mutex<QueryStats>>,
    /// Stops the algorithms once the query's timeout has passed.
    cancellation: Option<CancellationToken>,
    /// The graphs every sub-select reads: the calling query's dataset (#2033), narrowed for a
    /// caller limited to some graphs (#203). Networks built on it are cached apart.
    dataset: Option<QueryDataset>,
    /// Whether `dataset` is a caller's limit: what reads the store directly is then refused.
    limited: bool,
    /// What a caller under row rules sees (#202): every sub-select reads only those rows,
    /// and networks built on them are cached apart.
    rows: Option<RowView>,
    /// Whether the default graph is the union of all graphs (#949): `dataset` is then that
    /// union, not a caller's limit, and the shape filters read every graph.
    union: bool,
    /// How its sub-selects are planned.
    sub_selects: SubSelects,
}

impl PgrService {
    /// `evaluator` builds the evaluator used for edge queries (so they can call geo functions).
    pub fn new(
        store: Dataset,
        cache: Arc<NetworkCache>,
        evaluator: impl Fn() -> SparqlEvaluator + Send + Sync + 'static,
    ) -> Self {
        Self {
            store,
            cache,
            evaluator: Arc::new(evaluator),
            stats: Arc::default(),
            cancellation: None,
            dataset: None,
            limited: false,
            rows: None,
            union: false,
            sub_selects: SubSelects::default(),
        }
    }

    /// The same service on a store whose default graph is the union of all graphs (#949):
    /// its sub-selects read that union, and the shape filters and tables (`tt:shapes`,
    /// `tt:vehicle`, ...) read every graph as one, where they read the default graph
    /// otherwise. Not for a caller limited to some graphs.
    #[must_use]
    pub fn with_union_default_graph(&self) -> Self {
        let mut dataset = QueryDataset::new();
        dataset.set_default_graph_as_union();
        Self {
            dataset: Some(dataset),
            union: true,
            ..self.clone()
        }
    }

    /// The same service, its sub-selects (edges, points, restrictions, named edge queries)
    /// reading only `dataset` (#203). The shape filters and tables, which read the store
    /// directly, are refused.
    #[must_use]
    pub fn with_dataset(&self, dataset: QueryDataset) -> Self {
        Self {
            dataset: Some(dataset),
            limited: true,
            ..self.clone()
        }
    }

    /// The same service, its sub-selects reading `dataset`, that of the calling query (`FROM`,
    /// `USING`; #2033). The shape filters read its default graph too, which must then be one
    /// graph or all of them unless the call names a `tt:data_graph`. Not a limit: a network's
    /// `tt:edgeQuery` may also stand outside `dataset`, in the store's default graph.
    #[must_use]
    pub fn with_query_dataset(&self, dataset: QueryDataset) -> Self {
        Self {
            union: dataset.default_graph_graphs().is_none(),
            dataset: Some(dataset),
            ..self.clone()
        }
    }

    /// The same service, every sub-select reading only what `rows` shows (#202). As with
    /// [`PgrService::with_dataset`], what reads the store directly is refused.
    #[must_use]
    pub fn with_rows(&self, rows: RowView) -> Self {
        Self {
            rows: Some(rows),
            ..self.clone()
        }
    }

    /// The same service, its sub-selects planned as `sub_selects` says.
    #[must_use]
    pub fn with_sub_selects(&self, sub_selects: SubSelects) -> Self {
        Self {
            sub_selects,
            ..self.clone()
        }
    }

    /// The results of a sub-select: what this service's caller may see.
    fn evaluate(
        &self,
        evaluator: SparqlEvaluator,
        query: spargebra::Query,
    ) -> Result<QueryResults<'static>, PgrError> {
        self.sub_selects
            .evaluate(
                &self.store,
                evaluator,
                query,
                self.dataset.as_ref(),
                self.rows.as_ref(),
                None,
            )
            .map_err(|e| PgrError::EdgeQuery(Box::new(e)))
    }

    /// A network cache key: `key`, and the dataset when there is one.
    fn key(&self, key: String) -> String {
        let key = match &self.dataset {
            Some(d) => format!("{key}\n#dataset {d:?}"),
            None => key,
        };
        match &self.rows {
            Some(r) => format!("{key}\n#rows {:016x}", r.fingerprint()),
            None => key,
        }
    }

    /// Refuses what reads the store directly, for a caller limited to some graphs.
    fn unscoped(&self, what: &str) -> Result<(), PgrError> {
        if self.rows.is_some() {
            return Err(PgrError::Request(format!(
                "{what} is not available under row-level access rules"
            )));
        }
        if self.limited {
            return Err(PgrError::Request(format!(
                "{what} is not available with access to only some graphs"
            )));
        }
        Ok(())
    }

    /// The same service, with its algorithms and its sub-selects stopping once `token` is
    /// cancelled: the SERVICE call then fails with [`PgrError::Cancelled`]. The sub-selects
    /// also keep to the token's memory limit.
    pub fn with_cancellation_token(&self, token: CancellationToken) -> Self {
        let (evaluator, stop) = (Arc::clone(&self.evaluator), token.clone());
        Self {
            // Every sub-select's evaluator comes from here, also those that networks and
            // shape filters make.
            evaluator: Arc::new(move || evaluator().with_cancellation_token(stop.clone())),
            cancellation: Some(token),
            ..self.clone()
        }
    }

    pub fn last_stats(&self) -> QueryStats {
        *self.stats.lock_unpoisoned()
    }

    pub fn stats_handle(&self) -> Arc<Mutex<QueryStats>> {
        Arc::clone(&self.stats)
    }

    fn network(&self, request: &Request) -> Result<(Arc<Network>, bool), PgrError> {
        let Some(edges) = &request.edges else {
            return Err(PgrError::Request(
                "missing edge sub-select or tt:network".into(),
            ));
        };
        let (network, hit) = self.network_of(edges, request)?;
        if request.function.needs_cost() && !network.has_cost {
            return Err(PgrError::Request(
                "this function needs ?cost in the edge set".into(),
            ));
        }
        Ok((network, hit))
    }

    fn network_of(
        &self,
        edges: &EdgeSource,
        request: &Request,
    ) -> Result<(Arc<Network>, bool), PgrError> {
        match edges {
            EdgeSource::Query(pattern) => self.cache.get_or_build(
                self.key(edge_set_key(pattern)),
                request.directed,
                predicates_read(pattern),
                false,
                |old| self.made(old, pattern, request.directed, ""),
            ),
            EdgeSource::Network(iri) => {
                let pattern = self.named_edge_query(iri)?;
                // The network also depends on its definition.
                let reads = predicates_read(&pattern).map(|mut r| {
                    r.extend([format!("{TT}edgeQuery"), format!("{PGR}edgeQuery")]);
                    r
                });
                self.cache.get_or_build(
                    self.key(iri.as_str().to_owned()),
                    request.directed,
                    reads,
                    true,
                    |old| self.made(old, &pattern, request.directed, ""),
                )
            }
        }
    }

    /// The network of an edge query: `old` with the edges that writes touched evaluated again,
    /// or built from nothing.
    fn made(
        &self,
        old: Option<&Network>,
        pattern: &GraphPattern,
        directed: bool,
        prefix: &str,
    ) -> Result<Renewed, PgrError> {
        let (store, dataset) = (&self.store, self.dataset.as_ref());
        if let Some(old) = old.filter(|_| self.rows.is_none())
            && let Some(renewed) =
                old.renew(store, dataset, &*self.evaluator, pattern, directed, prefix)
        {
            return Ok(renewed);
        }
        let rows = self.rows.as_ref();
        let built = Network::build_prefixed(
            store,
            dataset,
            rows,
            &*self.evaluator,
            &self.sub_selects,
            pattern,
            directed,
            prefix,
            &HeldRows::new(self.cancellation.as_ref()),
        )?;
        Ok(Renewed::Changed(Box::new(built)))
    }

    /// The network without the edges the request's filter (`tt:constraint`, `tt:shapes`,
    /// `tt:vehicle`) rejects, cached on the network, and whether it was built now.
    fn filtered(
        &self,
        network: &Network,
        request: &Request,
    ) -> Result<Option<(Arc<Constrained>, bool)>, PgrError> {
        if request.shapes.is_some() || request.vehicle.is_some() {
            // The shapes are checked on the store's graphs, not the caller's.
            self.unscoped("tt:shapes or tt:vehicle")?;
        }
        let Some((key, rules)) = shapes::filter_key(&self.store, self.union, request)? else {
            return Ok(None);
        };
        let (filtered, built) = network.filtered(&key, |n| {
            shapes::rejects(&self.store, self.union, &*self.evaluator, n, request, rules)
        })?;
        if built {
            self.cache.fit(network);
        }
        shapes::tell(filtered.unused_rules.as_deref());
        Ok(Some((filtered, built)))
    }

    /// The literal `subject` has as `predicate` in `dataset` (`None`: the store's default
    /// graph), if any.
    fn stored_text(
        &self,
        subject: &NamedNode,
        predicate: &str,
        dataset: Option<&QueryDataset>,
    ) -> Result<Option<Literal>, PgrError> {
        let lookup = format!("SELECT ?q WHERE {{ {subject} <{predicate}> ?q }} LIMIT 1");
        let mut prepared = (self.evaluator)()
            .parse_query(&lookup)
            .map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
        if let Some(d) = dataset {
            *prepared.dataset_mut() = d.clone();
        }
        let results = self
            .store
            .execute_in(prepared, self.rows.as_ref())
            .map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
        let QueryResults::Solutions(mut solutions) = results else {
            unreachable!()
        };
        let term = solutions
            .next()
            .transpose()
            .map_err(|e| PgrError::EdgeQuery(Box::new(e)))?
            .and_then(|s| s.get("q").cloned());
        Ok(match term {
            Some(Term::Literal(l)) => Some(l),
            _ => None,
        })
    }

    /// Reads `<iri> tt:edgeQuery "SELECT ..."` from the store, or the `pgr:edgeQuery` of a
    /// network stored before #1934.
    fn named_edge_query(&self, iri: &NamedNode) -> Result<GraphPattern, PgrError> {
        let mut found = None;
        // For a query with `FROM`, the definition may also stand in the default graph.
        let outside = (!self.limited && self.dataset.is_some()).then_some(None);
        for dataset in std::iter::once(self.dataset.as_ref()).chain(outside) {
            for ns in [TT, PGR] {
                if found.is_none() {
                    found = self.stored_text(iri, &format!("{ns}edgeQuery"), dataset)?;
                }
            }
        }
        let Some(q) = found else {
            return Err(PgrError::Request(format!(
                "no tt:edgeQuery for network {iri}"
            )));
        };
        match spargebra::SparqlParser::new().parse_query(q.value()) {
            Ok(spargebra::Query::Select { pattern, .. }) => Ok(pattern),
            Ok(_) => Err(PgrError::Request(format!(
                "tt:edgeQuery of {iri} must be a SELECT"
            ))),
            Err(e) => Err(PgrError::Request(format!(
                "tt:edgeQuery of {iri} cannot be read: {e}"
            ))),
        }
    }

    /// Evaluates a restriction sub-select. Two shapes are accepted:
    /// `?path` (edge ids separated by spaces or commas) with an optional `?cost`, or one row
    /// per position: `?id ?seq ?edge` with an optional `?cost`. An unbound or missing `?cost`
    /// forbids the sequence; otherwise it is added to paths that traverse it.
    fn restrictions(
        &self,
        network: &Network,
        pattern: &GraphPattern,
    ) -> Result<Restrictions, PgrError> {
        let query = spargebra::Query::Select {
            dataset: None,
            pattern: pattern.clone(),
            base_iri: None,
        };
        let QueryResults::Solutions(solutions) = self.evaluate((self.evaluator)(), query)? else {
            unreachable!()
        };
        let position = |name: &str| {
            solutions
                .variables()
                .iter()
                .position(|v| v.as_str() == name)
        };
        let (path, id, seq, edge, cost) = (
            position("path"),
            position("id"),
            position("seq"),
            position("edge"),
            position("cost"),
        );
        let cost_of = |values: &[Option<Term>]| {
            cost.and_then(|c| values[c].as_ref())
                .and_then(number)
                .filter(|c| *c >= 0.0)
                .unwrap_or(f64::INFINITY)
        };
        let mut list = Vec::new();
        // Rows of the per-position shape, grouped by ?id.
        let mut sequences: std::collections::BTreeMap<String, Sequence> = Default::default();
        let held = HeldRows::new(self.cancellation.as_ref());
        for solution in solutions {
            let solution = solution.map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
            let values = solution.values();
            held.add_row(values)
                .map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
            if let Some(p) = path {
                let Some(Term::Literal(l)) = &values[p] else {
                    continue;
                };
                // An unknown edge can never be traversed, so neither can the sequence.
                let ids: Option<Vec<u32>> = l
                    .value()
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|s| !s.is_empty())
                    .map(|s| network.edge_id(s.trim_start_matches('<').trim_end_matches('>')))
                    .collect();
                if let Some(path) = ids {
                    list.push(Restriction {
                        path,
                        cost: cost_of(values),
                    });
                }
            } else {
                let (Some(i), Some(q), Some(e)) = (id, seq, edge) else {
                    return Err(PgrError::Request(
                        "a restriction sub-select projects ?path, or ?id ?seq ?edge".into(),
                    ));
                };
                let (Some(i), Some(q), Some(e)) = (&values[i], &values[q], &values[e]) else {
                    continue;
                };
                let Some(q) = number(q) else { continue };
                let entry = sequences
                    .entry(i.to_string())
                    .or_insert((f64::INFINITY, Vec::new()));
                entry.0 = entry.0.min(cost_of(values));
                entry
                    .1
                    .push((q, edge_key(e).and_then(|k| network.edge_id(k))));
            }
        }
        for (_, (cost, mut steps)) in sequences {
            steps.sort_by(|a, b| a.0.total_cmp(&b.0));
            if let Some(path) = steps.into_iter().map(|s| s.1).collect() {
                list.push(Restriction { path, cost });
            }
        }
        Ok(Restrictions::new(&list))
    }

    /// Evaluates a points sub-select: `?pid ?edge ?fraction` rows, the point's term, the edge
    /// it lies on and how far along it (0 at the source, 1 at the target).
    fn points(
        &self,
        network: &Network,
        pattern: &GraphPattern,
    ) -> Result<Vec<(Term, u32, f64)>, PgrError> {
        let query = spargebra::Query::Select {
            dataset: None,
            pattern: pattern.clone(),
            base_iri: None,
        };
        let QueryResults::Solutions(solutions) = self.evaluate((self.evaluator)(), query)? else {
            unreachable!()
        };
        let position = |name: &str| {
            solutions
                .variables()
                .iter()
                .position(|v| v.as_str() == name)
                .ok_or_else(|| PgrError::Request(format!("the points query must project ?{name}")))
        };
        let (pid, edge, fraction) = (position("pid")?, position("edge")?, position("fraction")?);
        let mut points = Vec::new();
        let held = HeldRows::new(self.cancellation.as_ref());
        for solution in solutions {
            let solution = solution.map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
            let values = solution.values();
            held.add_row(values)
                .map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
            let (Some(p), Some(e), Some(f)) = (&values[pid], &values[edge], &values[fraction])
            else {
                continue;
            };
            let (Some(e), Some(f)) = (edge_key(e).and_then(|k| network.edge_id(k)), number(f))
            else {
                continue;
            };
            points.push((p.clone(), e, f));
        }
        Ok(points)
    }

    /// Evaluates a sub-select: its variables and rows. The sub-select may call the pgr
    /// SERVICE itself, so that pgr_TSP can run over a pgr_dijkstraCostMatrix.
    fn select(&self, pattern: &GraphPattern) -> Result<SelectRows, PgrError> {
        let query = spargebra::Query::Select {
            dataset: None,
            pattern: pattern.clone(),
            base_iri: None,
        };
        let evaluator = (self.evaluator)()
            .with_service_handler(NamedNode::new_unchecked(PGR_SERVICE), self.clone());
        let QueryResults::Solutions(solutions) = self.evaluate(evaluator, query)? else {
            unreachable!()
        };
        let variables = solutions.variables().to_vec();
        let held = HeldRows::new(self.cancellation.as_ref());
        let mut rows = Vec::new();
        for solution in solutions {
            let solution = solution.map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
            let row = solution.values().to_vec();
            held.add_row(&row)
                .map_err(|e| PgrError::EdgeQuery(Box::new(e)))?;
            rows.push(row);
        }
        Ok((variables, rows))
    }

    /// The points and cost matrix of pgr_TSP (from `?start_vid ?end_vid ?agg_cost` rows) or
    /// pgr_TSPeuclidean (from `?id ?x ?y` rows).
    fn tsp_input(&self, request: &Request) -> Result<(Vec<Term>, CostMatrix), PgrError> {
        let (pattern, names) = match (&request.matrix, &request.coordinates) {
            (Some(m), _) => (m, ["start_vid", "end_vid", "agg_cost"]),
            (_, Some(c)) => (c, ["id", "x", "y"]),
            _ => unreachable!("checked by Request::parse"),
        };
        let (variables, rows) = self.select(pattern)?;
        let position = |name: &str| {
            variables
                .iter()
                .position(|v| v.as_str() == name)
                .ok_or_else(|| PgrError::Request(format!("the sub-select must project ?{name}")))
        };
        let (a, b, c) = (
            position(names[0])?,
            position(names[1])?,
            position(names[2])?,
        );
        let mut terms = Vec::new();
        for r in &rows {
            if request.matrix.is_some() {
                terms.extend(r[a].iter().chain(&r[b]).cloned());
            } else {
                terms.extend(r[a].iter().cloned());
            }
        }
        terms.sort_by_cached_key(Term::to_string);
        terms.dedup();
        let points = tables::sorted_points(terms);
        let cells = points.len().saturating_mul(points.len());
        if !cancel::fits(cells.saturating_mul(size_of::<f64>())) {
            return Err(PgrError::Cancelled);
        }
        let index: HashMap<&Term, u32> = points
            .iter()
            .enumerate()
            .map(|(i, t)| (t, i as u32))
            .collect();
        let matrix = if request.matrix.is_some() {
            CostMatrix::new(
                points.len(),
                rows.iter().filter_map(|r| {
                    let (Some(s), Some(t), Some(cost)) = (&r[a], &r[b], r[c].as_ref()) else {
                        return None;
                    };
                    Some((index[s], index[t], number(cost)?))
                }),
            )
        } else {
            let mut xy = vec![(f64::NAN, f64::NAN); points.len()];
            for r in &rows {
                if let (Some(id), Some(x), Some(y)) = (
                    &r[a],
                    r[b].as_ref().and_then(number),
                    r[c].as_ref().and_then(number),
                ) {
                    xy[index[id] as usize] = (x, y);
                }
            }
            CostMatrix::euclidean(&xy)
        };
        Ok((points, matrix))
    }

    /// The functions on edge geometries (see [`topology`]), over the rows of the edge set.
    fn topology_table(&self, request: &Request) -> Result<Vec<tables::Row>, PgrError> {
        let pattern = match &request.edges {
            Some(EdgeSource::Query(p)) => p.clone(),
            Some(EdgeSource::Network(iri)) => self.named_edge_query(iri)?,
            None => unreachable!("checked by Request::parse"),
        };
        let (variables, rows) = self.select(&pattern)?;
        let table = topology::Table { variables, rows };
        let tol = request.tolerance.unwrap_or(0.0);
        match request.function {
            PgrFunction::CheckTopology => topology::check_topology(&table, tol),
            PgrFunction::AnalyzeGraph => topology::analyze_graph(&table, tol),
            PgrFunction::BuildTopology => topology::build_topology(&table, tol),
            PgrFunction::NodeNetwork => topology::node_network(&table, tol),
            PgrFunction::SeparateCrossing | PgrFunction::SeparateTouching => topology::separate(
                &table,
                tol,
                request.function == PgrFunction::SeparateCrossing,
            ),
            PgrFunction::FindCloseEdges => {
                let points: Vec<(Term, Term)> = match &request.point_rows {
                    Some(p) => {
                        let (vars, rows) = self.select(p)?;
                        let at = |n: &str| vars.iter().position(|v| v.as_str() == n);
                        let (Some(pid), Some(geom)) = (at("pid"), at("geom")) else {
                            unreachable!("checked by Request::parse")
                        };
                        rows.into_iter()
                            .filter_map(|r| Some((r[pid].clone()?, r[geom].clone()?)))
                            .collect()
                    }
                    None => request
                        .point_geoms
                        .iter()
                        .map(|g| (g.clone(), g.clone()))
                        .collect(),
                };
                topology::find_close_edges(&table, &points, tol, request.cap)
            }
            f => unreachable!("{f:?} is not a topology function"),
        }
    }

    /// The functions whose results are tables rather than paths (see [`tables`]).
    fn run_table(
        &self,
        request: &Request,
        columns: &[&str],
    ) -> Result<(Arc<[Variable]>, Vec<QuerySolution>), PgrError> {
        let index: Vec<usize> = request
            .outputs
            .iter()
            .map(|(name, _)| tables::column_index(columns, name))
            .collect::<Result<_, _>>()?;
        let variables: Arc<[Variable]> = request
            .outputs
            .iter()
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>()
            .into();
        let mut stats = QueryStats::default();
        let table = match request.function {
            PgrFunction::Version | PgrFunction::FullVersion => {
                tables::version_table(request.function)
            }
            PgrFunction::CompatibilityShapes => {
                self.unscoped("tt:compatibilityShapes")?;
                let start = Instant::now();
                let table = shapes::compatibility_table(&self.store, self.union, request)?;
                stats.search = start.elapsed();
                table
            }
            PgrFunction::ShaclRules => {
                self.unscoped("tt:shaclRules")?;
                let start = Instant::now();
                let table =
                    shapes::rules_table(&self.store, self.union, &*self.evaluator, request)?;
                stats.search = start.elapsed();
                table
            }
            PgrFunction::Tsp | PgrFunction::TspEuclidean => {
                let (points, matrix) = self.tsp_input(request)?;
                let start = Instant::now();
                let table = tables::tsp_table(request, &points, &matrix)?;
                stats.search = start.elapsed();
                table
            }
            f if f.is_vrp() => {
                let (orders, vehicles) = required(
                    request.orders.as_ref().zip(request.vehicles.as_ref()),
                    "pgr:orders and pgr:vehicles",
                )?;
                let orders = self.select(orders)?;
                let vehicles = self.select(vehicles)?;
                let matrix = request
                    .matrix
                    .as_ref()
                    .map(|m| self.select(m))
                    .transpose()?;
                let start = Instant::now();
                let table = crate::vrp::vrp_table(request, &orders, &vehicles, matrix.as_ref())?;
                stats.search = start.elapsed();
                table
            }
            PgrFunction::CompatibilityReport => {
                if request.shapes.is_some() || request.vehicle.is_some() {
                    // The shapes are checked on the store's graphs, not the caller's.
                    self.unscoped("tt:shapes or tt:vehicle")?;
                }
                let (network, cache_hit) = self.network(request)?;
                let start = Instant::now();
                let route = !request.start_vids.is_empty() || !request.vias.is_empty();
                let table = if route {
                    let steps = self.unconstrained_route(request, &network)?;
                    shapes::report_route_table(
                        &self.store,
                        self.union,
                        &*self.evaluator,
                        &network,
                        request,
                        &steps,
                    )?
                } else {
                    shapes::report_table(
                        &self.store,
                        self.union,
                        &*self.evaluator,
                        &network,
                        request,
                        request.limit,
                    )?
                };
                (stats.cache_hit, stats.build, stats.search) =
                    (cache_hit, network.stats, start.elapsed());
                table
            }
            PgrFunction::RouteBlockers => {
                let (network, cache_hit) = self.network(request)?;
                let start = Instant::now();
                let table = self.route_blockers(request, &network)?;
                (stats.cache_hit, stats.build, stats.search) =
                    (cache_hit, network.stats, start.elapsed());
                table
            }
            PgrFunction::NetworkInfo => {
                let (network, cache_hit) = self.network(request)?;
                (stats.cache_hit, stats.build) = (cache_hit, network.stats);
                tables::network_info_table(request, &network, cache_hit)
            }
            f if f.is_topology() => {
                let start = Instant::now();
                let table = self.topology_table(request)?;
                stats.search = start.elapsed();
                table
            }
            _ => {
                let (network, cache_hit) = self.network(request)?;
                let filtered = self.filtered(&network, request)?;
                if let Some((c, true)) = &filtered {
                    stats.constraint = c.build;
                    stats.rules_checked = c.rules_checked;
                }
                let left_out = filtered.as_ref().map(|(c, _)| c.disabled.as_slice());
                let start = Instant::now();
                let table = tables::graph_table(request, &network, left_out)?;
                (stats.cache_hit, stats.build, stats.search) =
                    (cache_hit, network.stats, start.elapsed());
                table
            }
        };
        stats.result_rows = table.len();
        *self.stats.lock_unpoisoned() = stats;
        let solutions = table
            .into_iter()
            .map(|row| {
                let values: Vec<Option<Term>> = index.iter().map(|&i| row[i].clone()).collect();
                QuerySolution::from((Arc::clone(&variables), values))
            })
            .collect();
        Ok((variables, solutions))
    }

    fn run(&self, request: &Request) -> Result<(Arc<[Variable]>, Vec<QuerySolution>), PgrError> {
        if let Some(columns) = tables::columns(request.function) {
            return self.run_table(request, columns);
        }
        if request.function == PgrFunction::ParetoRoutes {
            return self.run_pareto(request);
        }
        let columns: Vec<Column> = request
            .outputs
            .iter()
            .map(|(name, _)| Column::parse(name, request.function))
            .collect::<Result<_, _>>()?;
        let variables: Arc<[Variable]> = request
            .outputs
            .iter()
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>()
            .into();
        let rows = match request.function {
            PgrFunction::RouteHierarchical | PgrFunction::Refine => {
                self.run_hierarchical(request, &columns)?
            }
            PgrFunction::RouteStaged => self.run_staged(request, &columns)?,
            _ => self.run_paths(request, &columns)?,
        };
        let solutions = rows
            .into_iter()
            .map(|r| QuerySolution::from((Arc::clone(&variables), r)))
            .collect();
        Ok((variables, solutions))
    }

    /// `tt:paretoRoutes` (see [`crate::pareto`]).
    fn run_pareto(
        &self,
        request: &Request,
    ) -> Result<(Arc<[Variable]>, Vec<QuerySolution>), PgrError> {
        let (network, cache_hit) = self.network(request)?;
        let filtered = self.filtered(&network, request)?;
        let filter = filtered.as_ref().map(|(c, _)| &**c);
        let names: Vec<String> = request.outputs.iter().map(|(n, _)| n.clone()).collect();
        let start = Instant::now();
        let table = crate::pareto::pareto_table(request, &network, filter, &names)?;
        *self.stats.lock_unpoisoned() = QueryStats {
            cache_hit,
            build: network.stats,
            search: start.elapsed(),
            result_rows: table.len(),
            ..QueryStats::default()
        };
        let variables: Arc<[Variable]> = request
            .outputs
            .iter()
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>()
            .into();
        let solutions = table
            .into_iter()
            .map(|r| QuerySolution::from((Arc::clone(&variables), r)))
            .collect();
        Ok((variables, solutions))
    }

    /// The steps of the route `tt:route` (or `pgr_dijkstraVia` with `pgr:via`) finds for a
    /// `tt:compatibilityReport` in route mode (#953), on the network without the rules and
    /// without `tt:constraint`: the edges it takes, in order (their ids in `network`), each
    /// with the cost of the route up to it. The rows of the vertices where a leg ends (edge
    /// -1 or -2) are left out.
    fn unconstrained_route(
        &self,
        request: &Request,
        network: &Network,
    ) -> Result<Vec<(u32, Option<Term>)>, PgrError> {
        let mut route = request.clone();
        let via = !request.vias.is_empty();
        route.function = if via {
            PgrFunction::DijkstraVia
        } else {
            PgrFunction::Dijkstra
        };
        route.constraint = None;
        route.shapes = None;
        route.shape_nodes = Vec::new();
        route.vehicle = None;
        route.given.clear();
        route.rules = None;
        route.rule_choice = None;
        route.chosen = None;
        route.limit = None;
        let agg = if via {
            Column::RouteAggCost
        } else {
            Column::AggCost
        };
        let rows = self.run_paths(&route, &[Column::Edge, agg])?;
        let id_of: HashMap<&Term, u32> = network
            .graph
            .edges
            .iter()
            .enumerate()
            .map(|(i, e)| (e, i as u32))
            .collect();
        let mut steps = Vec::with_capacity(rows.len());
        for mut row in rows {
            let agg_cost = row.pop().flatten();
            // A leg's end vertex: no edge.
            let Some(edge) = row.pop().flatten() else {
                continue;
            };
            // Both use the same network, so every edge of the route is in it; a mismatch is
            // an error rather than a shorter report.
            let id = id_of.get(&edge).ok_or_else(|| {
                PgrError::Request(format!(
                    "tt:compatibilityReport: the route's edge {edge} is not in the network"
                ))
            })?;
            steps.push((*id, agg_cost));
        }
        Ok(steps)
    }

    /// `tt:routeBlockers` (#945): for each start and end that `tt:route` finds no route
    /// between, the left-out edges of the route that crosses the fewest of them.
    fn route_blockers(
        &self,
        request: &Request,
        network: &Network,
    ) -> Result<Vec<tables::Row>, PgrError> {
        let filtered = self.filtered(network, request)?.map(|(c, _)| c);
        let left_out: &[bool] = filtered.as_ref().map_or(&[], |c| &c.disabled);
        let penalties = filtered
            .as_ref()
            .and_then(|c| c.grades.as_ref()?.penalties.as_deref());
        let augmented;
        let g = match &request.points {
            Some(pattern) => {
                let points = self.points(network, pattern)?;
                augmented = network.graph.with_points(&points, request.directed);
                &augmented
            }
            None => &network.graph,
        };
        let ends: Vec<(Option<u32>, &Term)> = request
            .end_vids
            .iter()
            .map(|t| (g.vertex_id(t), t))
            .collect();
        let targets: Vec<u32> = ends.iter().filter_map(|e| e.0).collect();
        let mut pairs = Vec::new();
        for start in &request.start_vids {
            go_on()?;
            let from = g.vertex_id(start);
            let mut found = from
                .map(|s| fewest_left_out(&g.graph, left_out, penalties, s, &targets))
                .unwrap_or_default()
                .into_iter();
            for (end, term) in &ends {
                let blocked = if from.is_none() {
                    Blocked::Reason("start_not_in_network")
                } else if end.is_none() {
                    Blocked::Reason("end_not_in_network")
                } else {
                    match found.next().flatten() {
                        Some(crossed) if crossed.is_empty() => continue,
                        Some(crossed) => Blocked::Edges(crossed, &g.vertices),
                        None => Blocked::Reason("disconnected"),
                    }
                };
                if !cancel::hold(blocked.bytes()) {
                    return Err(PgrError::Cancelled);
                }
                pairs.push((start, *term, blocked));
            }
        }
        shapes::blockers_table(
            &self.store,
            self.union,
            &*self.evaluator,
            network,
            request,
            &pairs,
        )
    }

    /// `tt:routeStaged` (#947): the cheapest route from each start to each end over the
    /// networks of all the vehicles, with the places to change between them.
    fn run_staged(&self, request: &Request, columns: &[Column]) -> Result<Vec<Row>, PgrError> {
        let (network, cache_hit) = self.network(request)?;
        let given = required(request.vehicle_values.as_ref(), "the vehicles")?;
        let (variables, rows) = self.select(given)?;
        let given = bound::Table { variables, rows };
        let vehicles = given.values_of(&Variable::new_unchecked("vehicle"));
        if vehicles.len() > MAX_STAGED {
            return Err(PgrError::Request(format!(
                "tt:{ROUTE_STAGED} takes at most {MAX_STAGED} vehicles, not {}",
                vehicles.len()
            )));
        }
        // Held for the whole search: the network keeps fewer of them than there may be vehicles.
        let mut filtered = Vec::with_capacity(vehicles.len());
        let mut stats = QueryStats {
            cache_hit,
            build: network.stats,
            ..QueryStats::default()
        };
        for vehicle in &vehicles {
            go_on()?;
            let mut own = request.clone();
            own.vehicle = Some(vehicle.clone());
            own.give(&given.variables, &given.rows)?;
            let (c, built) = required(self.filtered(&network, &own)?, "tt:rules")?;
            if built {
                stats.constraint += c.build;
                stats.rules_checked += c.rules_checked;
            }
            filtered.push(c);
        }
        let mut points = Vec::new();
        let augmented;
        let masked: Vec<Graph>;
        let (g, graphs): (_, Vec<&Graph>) = match &request.points {
            Some(pattern) => {
                points = self.points(&network, pattern)?;
                augmented = network.graph.with_points(&points, request.directed);
                masked = filtered
                    .iter()
                    .map(|c| {
                        let left = augmented.graph.without_edges(&c.disabled);
                        match c.penalties() {
                            Some(penalties) => left.with_penalties(penalties),
                            None => left,
                        }
                    })
                    .collect();
                (&augmented, masked.iter().collect())
            }
            None => (&network.graph, filtered.iter().map(|c| &c.graph).collect()),
        };
        let handovers = self.handovers(request, g, &vehicles)?;
        let targets: Vec<u32> = request
            .end_vids
            .iter()
            .filter_map(|t| g.vertex_id(t))
            .collect();
        let grades: Vec<Option<&Grades>> = filtered.iter().map(|c| c.grades.as_ref()).collect();
        let mut w = Writer::new(&network, g, columns, &points);
        let mut rows = Rows::default();
        let start = Instant::now();
        for s in request.start_vids.iter().filter_map(|t| g.vertex_id(t)) {
            go_on()?;
            let found = staged_routes(&graphs, &handovers, request.max_handovers, s, &targets);
            for route in found.into_iter().flatten() {
                if route.path.start_vid == route.path.end_vid {
                    continue;
                }
                let mut leg = 1;
                let steps = route.path.steps.iter().zip(&route.networks);
                let legs = Legs {
                    steps: steps
                        .map(|(step, &vehicle)| {
                            let of = (leg, vehicle as usize);
                            // The next leg starts after a handover.
                            leg += i64::from(step.edge.is_none());
                            of
                        })
                        .collect(),
                    vehicles: &vehicles,
                    grades: &grades,
                };
                let extra = Extra {
                    legs: Some(&legs),
                    ..Extra::default()
                };
                let path = if filtered.iter().any(|c| c.penalties().is_some()) {
                    w.without_penalties(route.path, |i| grades[legs.steps[i].1]?.penalties.as_ref())
                } else {
                    route.path
                };
                w.path(&mut rows, &path, 1, 0.0, &extra);
            }
        }
        let rows = rows.into_vec();
        stats.search = start.elapsed();
        stats.result_rows = rows.len();
        *self.stats.lock_unpoisoned() = stats;
        Ok(rows)
    }

    /// The places to change between `vehicles` that the request gives. A place that is not in
    /// the network and a vehicle that is not one of these are left out: the rows may be of
    /// more than this route.
    fn handovers(
        &self,
        request: &Request,
        g: &InternedGraph<Term>,
        vehicles: &[Term],
    ) -> Result<Vec<Handover>, PgrError> {
        let pattern = required(request.handovers.as_ref(), "the handovers")?;
        let (variables, rows) = self.select(pattern)?;
        let position = |name: &str| variables.iter().position(|v| v.as_str() == name);
        let (Some(node), Some(cost)) = (position("h_node"), position("h_cost")) else {
            unreachable!("checked by Request::parse")
        };
        let (from, to) = (position("h_from"), position("h_to"));
        let mut handovers = Vec::new();
        for row in &rows {
            // `None`: a vehicle that is not one of these; `Some(None)`: any.
            let vehicle = |column: Option<usize>| match column.and_then(|i| row[i].as_ref()) {
                Some(t) => Some(Some(vehicles.iter().position(|v| v == t)? as u32)),
                None => Some(None),
            };
            let place = row[node].as_ref().and_then(|t| g.vertex_id(t));
            let (Some(node), Some(from), Some(to)) = (place, vehicle(from), vehicle(to)) else {
                continue;
            };
            let cost = row[cost].as_ref();
            let Some(cost) = cost.and_then(number).filter(|c| c.is_finite() && *c >= 0.0) else {
                return Err(PgrError::Request(format!(
                    "?h_cost is a number of at least 0, not {}",
                    cost.map_or_else(|| "unbound".to_owned(), Term::to_string)
                )));
            };
            handovers.push(Handover {
                node,
                from,
                to,
                cost,
            });
        }
        Ok(handovers)
    }

    fn run_paths(&self, request: &Request, columns: &[Column]) -> Result<Vec<Row>, PgrError> {
        let (network, cache_hit) = self.network(request)?;
        let restrictions = match &request.restrictions {
            Some(pattern) => self.restrictions(&network, pattern)?,
            None => Restrictions::default(),
        };
        let (constrained, built) = match self.filtered(&network, request)? {
            Some((c, built)) => (Some(c), built),
            None => (None, false),
        };
        let disabled = constrained.as_ref().map(|c| c.disabled.as_slice());
        let rules_checked = match &constrained {
            Some(c) if built => c.rules_checked,
            _ => 0,
        };
        let mut constraint = match &constrained {
            Some(c) if built => c.build,
            _ => Duration::ZERO,
        };
        let augmented;
        let mut point_list = Vec::new();
        let g = match &request.points {
            Some(pattern) => {
                point_list = self.points(&network, pattern)?;
                augmented = network.graph.with_points(&point_list, request.directed);
                &augmented
            }
            None => &network.graph,
        };
        let masked;
        let graph: &Graph = match (&constrained, &request.points) {
            (Some(c), None) => &c.graph,
            (Some(c), Some(_)) => {
                let left = g.graph.without_edges(&c.disabled);
                masked = match c.penalties() {
                    Some(penalties) => left.with_penalties(penalties),
                    None => left,
                };
                &masked
            }
            (None, _) => &g.graph,
        };
        // The contraction hierarchy, when the query asks for it (built once per network, and
        // customized once per constraint).
        let contraction_start = Instant::now();
        let ch = (request.contracted && request.points.is_none()).then(|| network.hierarchy());
        let contraction = contraction_start.elapsed();
        let ch = match (&constrained, ch) {
            (Some(c), Some(_)) => {
                let start = Instant::now();
                let fresh = !c.is_customized();
                let h = network.constrained_hierarchy(c);
                if fresh {
                    constraint += start.elapsed();
                }
                Some(h)
            }
            (_, ch) => ch,
        };
        let periods = match request.function {
            PgrFunction::RouteAt => {
                let rejected = constrained.as_ref().map(|c| c.disabled.as_slice());
                Some(self.time_table(&network, request, rejected)?)
            }
            _ => None,
        };
        let vid = |t: &Term| g.vertex_id(t);
        let starts: Vec<(u32, &Term)> = request
            .start_vids
            .iter()
            .filter_map(|t| Some((vid(t)?, t)))
            .collect();
        let ends: Vec<(u32, &Term)> = request
            .end_vids
            .iter()
            .filter_map(|t| Some((vid(t)?, t)))
            .collect();

        let mut w = Writer::new(&network, g, columns, &point_list);
        w.grades = constrained.as_ref().and_then(|c| c.grades.as_ref());
        let search_start = Instant::now();
        let mut rows = Rows::default();
        let none = Extra::default();

        // One `start_vid, end_vid, agg_cost` row (the *Cost functions).
        let push_cost = |rows: &mut Rows, s: &Term, t: &Term, cost: f64| {
            let cell = |c: &Column| match c {
                Column::StartVid => Some(s.clone()),
                Column::EndVid => Some(t.clone()),
                Column::AggCost => Some(Literal::from(cost).into()),
                _ => None,
            };
            rows.push(columns.iter().map(cell).collect());
        };

        SPACES.with(|spaces| -> Result<(), PgrError> {
            let (a, b, c) = &mut *spaces.borrow_mut();
            match request.function {
                PgrFunction::Dijkstra => {
                    let targets: Vec<u32> = ends.iter().map(|e| e.0).collect();
                    for &(s, _) in &starts {
                        go_on()?;
                        for p in shortest(graph, ch, a, c, s, &targets)
                            .into_iter()
                            .flatten()
                        {
                            if p.start_vid != p.end_vid {
                                w.path(&mut rows, &w.own_costs(p), 1, 0.0, &none);
                            }
                        }
                    }
                }
                PgrFunction::RouteAt => {
                    let table = required(periods.as_ref(), "the timetable periods")?;
                    let departure = required(request.departure.as_ref(), "tt:departure")?;
                    let (start, date_time) = time::seconds(departure).ok_or_else(|| {
                        PgrError::Request(
                            "tt:departure must be a number or an xsd:dateTime".into(),
                        )
                    })?;
                    let extra = Extra {
                        time: Some((start, date_time)),
                        ..Extra::default()
                    };
                    let targets: Vec<u32> = ends.iter().map(|e| e.0).collect();
                    for &(s, _) in &starts {
                        go_on()?;
                        for p in td_dijkstra(graph, a, table, s, &targets, start, request.wait)
                            .into_iter()
                            .flatten()
                        {
                            if p.start_vid != p.end_vid {
                                w.path(&mut rows, &p, 1, 0.0, &extra);
                            }
                        }
                    }
                }
                PgrFunction::BdDijkstra
                | PgrFunction::BdDijkstraCost
                | PgrFunction::AStar
                | PgrFunction::AStarCost
                | PgrFunction::BdAStar
                | PgrFunction::BdAStarCost => {
                    let astar_like = !matches!(
                        request.function,
                        PgrFunction::BdDijkstra | PgrFunction::BdDijkstraCost
                    );
                    if astar_like && !graph.has_coords() {
                        return Err(PgrError::Request(
                            "pgr_aStar needs ?x1 ?y1 ?x2 ?y2 in the edge set".into(),
                        ));
                    }
                    let heuristic = Heuristic::from_code(request.heuristic)
                        .ok_or_else(|| PgrError::Request("pgr:heuristic must be 0..6".into()))?;
                    // The bidirectional A* returns the same paths as A*.
                    for &(s, s_term) in &starts {
                        go_on()?;
                        for &(t, t_term) in &ends {
                            if s == t {
                                continue;
                            }
                            let p = if astar_like {
                                astar(graph, a, s, t, heuristic, request.factor)
                            } else {
                                match ch {
                                    Some(_) => shortest(graph, ch, a, c, s, &[t]).pop().flatten(),
                                    None => bd_dijkstra(graph, a, b, s, t),
                                }
                            };
                            match p {
                                Some(p) if request.function.is_cost() => {
                                    push_cost(&mut rows, s_term, t_term, p.total_cost())
                                }
                                Some(p) => w.path(&mut rows, &p, 1, 0.0, &none),
                                None => {}
                            }
                        }
                    }
                }
                PgrFunction::Ksp => {
                    // Numbered on over the pairs, which come in the order of the vertices.
                    let (mut starts, mut ends) = (starts.clone(), ends.clone());
                    starts.sort_by(|x, y| tables::id_order(x.1, y.1));
                    ends.sort_by(|x, y| tables::id_order(x.1, y.1));
                    let mut number = request.paths_before;
                    for &(s, _) in &starts {
                        go_on()?;
                        for &(t, _) in &ends {
                            go_on()?;
                            for p in ksp(graph, a, s, t, request.k, request.heap_paths) {
                                number += 1;
                                w.path(&mut rows, &w.own_costs(p), number, 0.0, &none);
                            }
                        }
                    }
                }
                PgrFunction::AlternativeRoutes => {
                    let groups = request
                        .group_by
                        .as_deref()
                        .map(|column| network.edge_groups(column))
                        .transpose()?;
                    let wanted = Alternatives {
                        k: request.k,
                        max_shared: request.max_shared,
                        max_stretch: request.max_stretch,
                        groups: groups.as_deref(),
                    };
                    for &(s, _) in &starts {
                        go_on()?;
                        for &(t, _) in &ends {
                            go_on()?;
                            for (i, p) in alternative_routes(graph, a, s, t, &wanted)
                                .into_iter()
                                .enumerate()
                            {
                                w.path(&mut rows, &w.own_costs(p), i as i64 + 1, 0.0, &none);
                            }
                        }
                    }
                }
                PgrFunction::TurnRestrictedPath => {
                    for &(s, _) in &starts {
                        go_on()?;
                        for &(t, _) in &ends {
                            go_on()?;
                            let paths = turn_restricted_path(
                                graph,
                                a,
                                &restrictions,
                                s,
                                t,
                                request.k,
                                request.heap_paths,
                                request.stop_on_first,
                                request.strict,
                            );
                            for (i, p) in paths.iter().enumerate() {
                                w.path(&mut rows, p, i as i64 + 1, 0.0, &none);
                            }
                        }
                    }
                }
                PgrFunction::Trsp => {
                    let targets: Vec<u32> = ends.iter().map(|e| e.0).collect();
                    for &(s, _) in &starts {
                        go_on()?;
                        for p in trsp(graph, a, &restrictions, s, &targets)
                            .into_iter()
                            .flatten()
                        {
                            if p.start_vid != p.end_vid {
                                w.path(&mut rows, &p, 1, 0.0, &none);
                            }
                        }
                    }
                }
                PgrFunction::DijkstraVia | PgrFunction::TrspVia => {
                    // One leg per consecutive pair of via vertices, numbered by its place; an
                    // unknown vertex or a missing leg is skipped, or empties the result when
                    // pgr:strict is true.
                    let plain = request.function == PgrFunction::DijkstraVia;
                    let vias: Vec<Option<u32>> = request.vias.iter().map(vid).collect();
                    let mut legs: Vec<(i64, Path)> = Vec::new();
                    for (number, pair) in (1..).zip(vias.windows(2)) {
                        go_on()?;
                        // With U_turn_on_edge false a leg does not go back along the edge that
                        // the one before arrived by, unless there is no other way.
                        let back = legs
                            .last()
                            .filter(|(n, _)| !request.u_turn_on_edge && n + 1 == number)
                            .and_then(|(_, p)| p.steps.iter().rev().nth(1))
                            .and_then(|s| Some((s.edge?, s.node)));
                        let leg = match (pair[0], pair[1]) {
                            (Some(s), Some(t)) if s != t => {
                                let mut turning = |avoid| {
                                    trsp_avoiding(graph, a, &restrictions, s, &[t], avoid)
                                        .pop()
                                        .flatten()
                                };
                                back.and_then(|_| turning(back)).or_else(|| {
                                    if plain {
                                        shortest(graph, ch, a, c, s, &[t]).pop().flatten()
                                    } else {
                                        trsp(graph, a, &restrictions, s, &[t]).pop().flatten()
                                    }
                                })
                            }
                            _ => None,
                        };
                        if leg.is_none() && request.strict {
                            legs.clear();
                            break;
                        }
                        legs.extend(leg.map(|l| (number, l)));
                    }
                    let mut route = 0.0;
                    for (number, p) in legs {
                        let p = if plain { w.own_costs(p) } else { p };
                        w.path(&mut rows, &p, number, route, &none);
                        route += p.total_cost();
                    }
                }
                PgrFunction::ConnectedComponents | PgrFunction::StrongComponents => {
                    let labels = if request.function == PgrFunction::ConnectedComponents {
                        connected_components(graph)
                    } else {
                        strong_components(graph)
                    };
                    // Name each component by its smallest vertex term, as pgRouting names it
                    // by its smallest vertex id; list components and their vertices in that
                    // order: numbers by value, others by their text.
                    let local;
                    let rank: &[u32] = if std::ptr::eq(g, &network.graph) {
                        network.vertex_ranks()
                    } else {
                        local = crate::network::vertex_ranks(&g.vertices);
                        &local
                    };
                    let mut name: std::collections::HashMap<u32, usize> = Default::default();
                    for (v, &l) in labels.iter().enumerate() {
                        let n = name.entry(l).or_insert(v);
                        if rank[v] < rank[*n] {
                            *n = v;
                        }
                    }
                    let mut members: Vec<usize> = (0..labels.len()).collect();
                    if disabled.is_some() {
                        // A vertex without an edge left is not in the network.
                        let used = tables::used_vertices(g, disabled);
                        members.retain(|&v| used[v]);
                    }
                    members.sort_unstable_by_key(|&v| {
                        (u64::from(rank[name[&labels[v]]]) << 32) | u64::from(rank[v])
                    });
                    let names: std::collections::HashMap<u32, &Term> =
                        name.iter().map(|(&l, &v)| (l, &g.vertices[v])).collect();
                    let wants = |k: fn(&Column) -> bool| columns.iter().any(k);
                    let mut sizes: std::collections::HashMap<u32, usize> = Default::default();
                    if wants(|c| matches!(c, Column::Size)) {
                        for &l in &labels {
                            *sizes.entry(l).or_default() += 1;
                        }
                    }
                    if wants(|c| matches!(c, Column::Size))
                        && !wants(|c| matches!(c, Column::Node))
                    {
                        // One row per component, in the order of their names.
                        let mut seq = 0;
                        for (i, &v) in members.iter().enumerate() {
                            if i > 0 && labels[members[i - 1]] == labels[v] {
                                continue;
                            }
                            seq += 1;
                            let l = labels[v];
                            let cell = |c: &Column| -> Option<Term> {
                                match c {
                                    Column::Seq => Some(Literal::from(seq as i64).into()),
                                    Column::Component => Some(names[&l].clone()),
                                    Column::Size => Some(Literal::from(sizes[&l] as i64).into()),
                                    _ => None,
                                }
                            };
                            rows.push(columns.iter().map(cell).collect());
                        }
                    } else {
                        for (seq, v) in members.into_iter().enumerate() {
                            let cell = |c: &Column| -> Option<Term> {
                                match c {
                                    Column::Seq => Some(Literal::from(seq as i64 + 1).into()),
                                    Column::Component => Some(names[&labels[v]].clone()),
                                    Column::Node => Some(g.vertices[v].clone()),
                                    Column::Size => {
                                        Some(Literal::from(sizes[&labels[v]] as i64).into())
                                    }
                                    _ => None,
                                }
                            };
                            rows.push(columns.iter().map(cell).collect());
                        }
                    }
                }
                PgrFunction::ArticulationPoints | PgrFunction::Bridges => {
                    let (cuts, bridges) = cut_vertices_and_edges(graph);
                    let terms: Vec<&Term> = if request.function == PgrFunction::Bridges {
                        bridges.iter().map(|&e| &g.edges[e as usize]).collect()
                    } else {
                        cuts.iter().map(|&v| &g.vertices[v as usize]).collect()
                    };
                    let mut terms: Vec<(String, &Term)> =
                        terms.into_iter().map(|t| (t.to_string(), t)).collect();
                    terms.sort_by(|x, y| x.0.cmp(&y.0));
                    for (seq, (_, t)) in terms.into_iter().enumerate() {
                        let cell = |c: &Column| -> Option<Term> {
                            match c {
                                Column::Seq => Some(Literal::from(seq as i64 + 1).into()),
                                Column::Node | Column::Edge => Some(t.clone()),
                                _ => None,
                            }
                        };
                        rows.push(columns.iter().map(cell).collect());
                    }
                }
                PgrFunction::DijkstraCost => {
                    // One search per start, in parallel: the graph is read-only and each
                    // thread has its own search space.
                    use rayon::prelude::*;
                    let targets: Vec<u32> = ends.iter().map(|e| e.0).collect();
                    let pairs = starts.len().saturating_mul(ends.len());
                    if !cancel::fits(pairs.saturating_mul(size_of::<Option<f64>>())) {
                        return Err(PgrError::Cancelled);
                    }
                    let costs: Vec<Vec<Option<f64>>> = if starts.len() > 1 {
                        let control = cancel::current();
                        starts
                            .par_iter()
                            .map_init(
                                || (SearchSpace::new(), CchSpace::new()),
                                |(a, c), &(s, _)| {
                                    cancel::scope(control.clone(), || {
                                        shortest(graph, ch, a, c, s, &targets)
                                    })
                                        .into_iter()
                                        .map(|p| {
                                            p.filter(|p| p.start_vid != p.end_vid)
                                                .map(|p| p.total_cost())
                                        })
                                        .collect()
                                },
                            )
                            .collect()
                    } else {
                        starts
                            .iter()
                            .map(|&(s, _)| {
                                shortest(graph, ch, a, c, s, &targets)
                                    .into_iter()
                                    .map(|p| {
                                        p.filter(|p| p.start_vid != p.end_vid)
                                            .map(|p| p.total_cost())
                                    })
                                    .collect()
                            })
                            .collect()
                    };
                    for (&(_, s_term), costs) in starts.iter().zip(costs) {
                        for (cost, (_, t_term)) in costs.into_iter().zip(&ends) {
                            if let Some(cost) = cost {
                                push_cost(&mut rows, s_term, t_term, cost);
                            }
                        }
                    }
                }
                PgrFunction::DijkstraNear | PgrFunction::DijkstraNearCost => {
                    // The `cap` cheapest paths from any start to any end, or with `global
                    // false` from each start; cheapest first, ties by input order.
                    let targets: Vec<u32> = ends.iter().map(|e| e.0).collect();
                    let mut is_target = vec![false; graph.num_vertices()];
                    for &t in &targets {
                        is_target[t as usize] = true;
                    }
                    let by_cost = |x: &(Path, &Term, &Term), y: &(Path, &Term, &Term)| {
                        x.0.total_cost().total_cmp(&y.0.total_cost())
                    };
                    let mut found = Vec::new();
                    for &(s, s_term) in &starts {
                        go_on()?;
                        let paths = match ch {
                            Some(ch) => cch_dijkstra(ch, c, s, &targets),
                            None => {
                                dijkstra_nearest(graph, a, s, &targets, &is_target, request.cap)
                            }
                        };
                        let mut near: Vec<_> = paths
                            .into_iter()
                            .zip(&ends)
                            .filter_map(|(p, &(_, t_term))| Some((p?, s_term, t_term)))
                            .filter(|(p, ..)| p.start_vid != p.end_vid)
                            .collect();
                        near.sort_by(by_cost);
                        near.truncate(request.cap);
                        found.append(&mut near);
                    }
                    found.sort_by(by_cost);
                    if request.global {
                        found.truncate(request.cap);
                    }
                    for (i, (p, s_term, t_term)) in found.iter().enumerate() {
                        if request.function == PgrFunction::DijkstraNearCost {
                            push_cost(&mut rows, s_term, t_term, p.total_cost());
                        } else {
                            w.path(&mut rows, p, i as i64 + 1, 0.0, &none);
                        }
                    }
                }
                PgrFunction::FloydWarshall | PgrFunction::Johnson => {
                    // All pairs: one full search from every vertex, in pgRouting's id order,
                    // as the rows are.
                    let local;
                    let rank: &[u32] = if std::ptr::eq(g, &network.graph) {
                        network.vertex_ranks()
                    } else {
                        local = crate::network::vertex_ranks(&g.vertices);
                        &local
                    };
                    let mut order: Vec<u32> = (0..graph.num_vertices() as u32).collect();
                    order.sort_unstable_by_key(|&v| rank[v as usize]);
                    for s in order {
                        go_on()?;
                        let mut reached = driving_distance(graph, a, s, f64::INFINITY);
                        reached.sort_unstable_by_key(|r| rank[r.node as usize]);
                        for r in reached {
                            if r.node != s {
                                let (from, to) =
                                    (&g.vertices[s as usize], &g.vertices[r.node as usize]);
                                push_cost(&mut rows, from, to, r.agg_cost);
                            }
                        }
                    }
                }
                PgrFunction::Kruskal | PgrFunction::Prim => {
                    // Cheapest first; equal costs by edge term, so the order does not depend
                    // on how the network was built.
                    let mut forest = minimum_spanning_forest(graph);
                    forest.sort_by_cached_key(|&(e, cost)| {
                        (OrderedCost(cost), g.edges[e as usize].to_string())
                    });
                    let mut total = 0.0;
                    for (seq, (e, cost)) in forest.into_iter().enumerate() {
                        total += cost;
                        let cell = |c: &Column| -> Option<Term> {
                            match c {
                                Column::Seq => Some(Literal::from(seq as i64 + 1).into()),
                                Column::Edge => Some(g.edges[e as usize].clone()),
                                Column::Cost => Some(Literal::from(cost).into()),
                                Column::AggCost => Some(Literal::from(total).into()),
                                _ => None,
                            }
                        };
                        rows.push(columns.iter().map(cell).collect());
                    }
                }
                PgrFunction::BellmanFord
                | PgrFunction::EdwardMoore
                | PgrFunction::DagShortestPath
                | PgrFunction::BinaryBreadthFirstSearch => {
                    for &(s, _) in &starts {
                        go_on()?;
                        // No tree (a cycle for the DAG search) gives no paths, as in pgRouting.
                        let tree: Option<ShortestTree> = match request.function {
                            PgrFunction::BellmanFord => bellman_ford(graph, s),
                            PgrFunction::EdwardMoore => edward_moore(graph, s),
                            PgrFunction::DagShortestPath => dag_shortest_paths(graph, s),
                            _ => Some(binary_bfs(graph, s).map_err(|w| {
                                PgrError::Request(format!(
                                    "pgr_binaryBreadthFirstSearch needs arc costs of 0 and one other value, not also {w}"
                                ))
                            })?),
                        };
                        let Some(tree) = tree else { continue };
                        for &(t, _) in &ends {
                            go_on()?;
                            if t != s
                                && let Some(p) = tree.path(t)
                            {
                                w.path(&mut rows, &p, 1, 0.0, &none);
                            }
                        }
                    }
                }
                PgrFunction::EdgeDisjointPaths
                | PgrFunction::HawickCircuits
                | PgrFunction::ChinesePostman => {
                    // On the view, so ties break by id as in pgRouting.
                    // Points are not accepted here, so `g` is the network's graph.
                    let view = View::new(&network, request.directed, disabled);
                    let paths: Vec<Path> = match request.function {
                        PgrFunction::EdgeDisjointPaths => {
                            let mut paths = Vec::new();
                            for s in request.start_vids.iter().filter_map(|t| view.vertex(t)) {
                                for t in request.end_vids.iter().filter_map(|t| view.vertex(t)) {
                                    go_on()?;
                                    paths.extend(edge_disjoint_paths(&view.graph, s, t));
                                }
                            }
                            paths
                        }
                        PgrFunction::HawickCircuits => circuits(&view.graph),
                        _ => chinese_postman(&view.graph)
                            .filter(|p| !p.steps.is_empty())
                            .into_iter()
                            .collect(),
                    };
                    for (i, p) in paths.into_iter().enumerate() {
                        w.path(&mut rows, &view.to_network(p), i as i64 + 1, 0.0, &none);
                    }
                }
                PgrFunction::DrivingDistance => {
                    let max = request.distance.unwrap_or(f64::INFINITY);
                    let mut seq = 0i64;
                    let runs = if request.equicost { 1 } else { starts.len() };
                    for run in 0..runs {
                        go_on()?;
                        let reached = if request.equicost {
                            let starts: Vec<u32> = starts.iter().map(|s| s.0).collect();
                            driving_distance_equicost(graph, &starts, max)
                        } else {
                            driving_distance(graph, a, starts[run].0, max)
                        };
                        for n in reached {
                            seq += 1;
                            let cell = |c: &Column| -> Option<Term> {
                                match c {
                                    Column::Seq => Some(Literal::from(seq).into()),
                                    Column::StartVid => {
                                        Some(g.vertices[n.start_vid as usize].clone())
                                    }
                                    Column::Node => Some(g.vertices[n.node as usize].clone()),
                                    Column::Pred => Some(g.vertices[n.pred as usize].clone()),
                                    Column::Edge => n.edge.map(|e| g.edges[e as usize].clone()),
                                    Column::Depth => Some(Literal::from(i64::from(n.depth)).into()),
                                    Column::Cost => Some(Literal::from(n.cost).into()),
                                    Column::AggCost => Some(Literal::from(n.agg_cost).into()),
                                    Column::Geom => {
                                        let (line, crs) = w.oriented(n.pred, n.node, n.edge?)?;
                                        Some(geometry::line_literal(line, &crs))
                                    }
                                    _ => None,
                                }
                            };
                            rows.push(columns.iter().map(cell).collect());
                        }
                    }
                }
                PgrFunction::Isochrone => {
                    let max = request.distance.unwrap_or(f64::INFINITY);
                    let xy = network.vertex_xy();
                    let at = |v: u32| -> Option<Coord> {
                        let (x, y) = match graph.coords() {
                            Some(c) => c[v as usize],
                            None => (*xy.get(v as usize)?)?,
                        };
                        Some(Coord { x, y })
                    };
                    for (seq, &(s, s_term)) in starts.iter().enumerate() {
                        let reached = driving_distance(graph, a, s, max);
                        let mut crs = None;
                        let mut points = Vec::new();
                        for n in &reached {
                            let u = n.node;
                            points.extend(at(u));
                            let d = n.agg_cost;
                            for (v, cost, e) in graph.arcs(u) {
                                let line = w.oriented(u, v, e);
                                if crs.is_none() {
                                    crs = line.as_ref().map(|l| l.1.clone());
                                }
                                if d + cost <= max {
                                    // Reached all along: its shape, if it has one.
                                    if let Some((l, _)) = line {
                                        points.extend_from_slice(&l);
                                    }
                                    continue;
                                }
                                // Reached part of the way.
                                let f = if cost > 0.0 { (max - d) / cost } else { 1.0 };
                                match (line, at(u), at(v)) {
                                    (Some((l, _)), _, _) => {
                                        points.push(geometry::interpolate(&l, f))
                                    }
                                    (None, Some(p), Some(q)) => points.push(Coord {
                                        x: p.x + (q.x - p.x) * f,
                                        y: p.y + (q.y - p.y) * f,
                                    }),
                                    _ => {}
                                }
                            }
                        }
                        let hull = geometry::hull(&points, request.concavity)
                            .map(|h| geometry::literal(&h, crs.as_ref().unwrap_or(&Crs::Crs84)));
                        let far = reached.iter().map(|n| n.agg_cost).fold(0.0, f64::max);
                        let cell = |c: &Column| -> Option<Term> {
                            match c {
                                Column::Seq => Some(Literal::from(seq as i64 + 1).into()),
                                Column::StartVid => Some(s_term.clone()),
                                Column::Geom => hull.clone(),
                                Column::AggCost => Some(Literal::from(far).into()),
                                _ => None,
                            }
                        };
                        rows.push(columns.iter().map(cell).collect());
                    }
                }
                f => unreachable!("{f:?} is a table function"),
            }
            Ok(())
        })?;
        let search = search_start.elapsed();
        *self.stats.lock_unpoisoned() = QueryStats {
            cache_hit,
            build: network.stats,
            contraction,
            constraint,
            rules_checked,
            search,
            result_rows: rows.len(),
        };
        Ok(rows.into_vec())
    }

    /// tt:routeAt's periods: `?edge ?t_from ?t_to [?t_cost] [?t_reverse_cost]` rows. An
    /// unbound `?t_from` or `?t_to` leaves the period open on that side; an unbound,
    /// negative or infinite `?t_cost` closes the edge.
    /// `rejected`: the edges that the request's filter leaves out, by edge id.
    fn time_table(
        &self,
        network: &Network,
        request: &Request,
        rejected: Option<&[bool]>,
    ) -> Result<TimeTable, PgrError> {
        let rows = network.edge_rows();
        let edge_source: Vec<u32> = rows
            .iter()
            .map(|&r| network.graph.rows[r as usize].source)
            .collect();
        let Some(pattern) = &request.periods else {
            return Ok(TimeTable::new(edge_source, []));
        };
        let (vars, values) = self.select(pattern)?;
        let at = |n: &str| vars.iter().position(|v| v.as_str() == n);
        let (edge, from, to, cost, reverse) = (
            required(at("edge"), "?edge")?,
            at("t_from"),
            at("t_to"),
            at("t_cost"),
            at("t_reverse_cost"),
        );
        let mut periods = Vec::new();
        for r in &values {
            let Some(e) = r[edge]
                .as_ref()
                .and_then(edge_key)
                .and_then(|k| network.edge_id(k))
            else {
                continue;
            };
            let time = |p: Option<usize>, open: f64| -> Result<f64, PgrError> {
                match p.and_then(|p| r[p].as_ref()) {
                    None => Ok(open),
                    Some(t) => time::seconds(t).map(|t| t.0).ok_or_else(|| {
                        PgrError::Request(format!("{t} is not a time (a number or xsd:dateTime)"))
                    }),
                }
            };
            let num = |p: Option<usize>| p.and_then(|p| r[p].as_ref()).and_then(number);
            periods.push((
                e,
                Period {
                    from: time(from, f64::NEG_INFINITY)?,
                    to: time(to, f64::INFINITY)?,
                    cost: num(cost).unwrap_or(f64::INFINITY),
                    reverse_cost: num(reverse),
                },
            ));
        }
        let keep = |e: u32| !rejected.is_some_and(|r| r[e as usize]);
        Ok(TimeTable::new(edge_source, periods).with_departures(
            &network.graph.rows,
            request.directed,
            keep,
        ))
    }

    /// The fine network of tt:routeHierarchical.
    fn fine_network(&self, request: &Request) -> Result<Arc<Network>, PgrError> {
        let fine = required(request.fine.as_ref(), "pgr:fine")?;
        let (network, _) = match fine {
            EdgeSource::Query(pattern) => self.cache.get_or_build(
                self.key(edge_set_key(pattern)),
                request.directed,
                predicates_read(pattern),
                false,
                |old| self.made(old, pattern, request.directed, "fine_"),
            )?,
            EdgeSource::Network(_) => self.network_of(fine, request)?,
        };
        Ok(network)
    }

    /// tt:routeHierarchical and tt:refine. The coarse route (searched on the coarse
    /// network, or given) names coarse edges; the mapping gives the fine edges of each. The
    /// fine route is the cheapest path between the fine start and end vertices using only
    /// those fine edges (the corridor), or, when the corridor does not connect them, using
    /// any fine edge.
    fn run_hierarchical(
        &self,
        request: &Request,
        columns: &[Column],
    ) -> Result<Vec<Row>, PgrError> {
        let mut stats = QueryStats::default();
        let (fine, coarse_edges): (Arc<Network>, Vec<Term>) = match request.function {
            PgrFunction::RouteHierarchical => {
                let (coarse, hit) = self.network(request)?;
                stats.cache_hit = hit;
                stats.build = coarse.stats;
                let vid = |t: &Term| coarse.graph.vertex_id(t);
                let path = match (vid(&request.start_vids[0]), vid(&request.end_vids[0])) {
                    (Some(s), Some(t)) if s != t => SPACES.with(|spaces| {
                        let (a, _, c) = &mut *spaces.borrow_mut();
                        let ch = request.contracted.then(|| coarse.hierarchy());
                        shortest(&coarse.graph.graph, ch, a, c, s, &[t])
                            .pop()
                            .flatten()
                    }),
                    _ => None,
                };
                let Some(path) = path else {
                    return Ok(Vec::new());
                };
                let edges = path
                    .steps
                    .iter()
                    .filter_map(|s| s.edge)
                    .map(|e| coarse.graph.edges[e as usize].clone())
                    .collect();
                (self.fine_network(request)?, edges)
            }
            _ => {
                let (fine, hit) = self.network(request)?;
                stats.cache_hit = hit;
                stats.build = fine.stats;
                let pattern = required(request.coarse_route.as_ref(), "pgr:coarseRoute")?;
                let (vars, rows) = self.select(pattern)?;
                let at = |n: &str| vars.iter().position(|v| v.as_str() == n);
                let edge = required(at("coarse_edge"), "?coarse_edge")?;
                // In the order of ?seq or ?path_seq when given, else as the rows come.
                let mut list: Vec<(f64, Term)> = rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| {
                        let order = at("seq")
                            .or(at("path_seq"))
                            .and_then(|p| r[p].as_ref())
                            .and_then(number)
                            .unwrap_or(i as f64);
                        Some((order, r[edge].clone()?))
                    })
                    .collect();
                list.sort_by(|a, b| a.0.total_cmp(&b.0));
                (fine, list.into_iter().map(|x| x.1).collect())
            }
        };
        if request.function == PgrFunction::RouteHierarchical && !fine.has_cost {
            return Err(PgrError::Request(
                "the fine network needs ?fine_cost".into(),
            ));
        }
        // Fine edges by coarse edge.
        let (vars, rows) = self.select(required(request.mapping.as_ref(), "pgr:mapping")?)?;
        let at = |n: &str| vars.iter().position(|v| v.as_str() == n);
        let (ce, fe) = (
            required(at("coarse_edge"), "?coarse_edge")?,
            required(at("fine_edge"), "?fine_edge")?,
        );
        let route: HashMap<&Term, usize> = coarse_edges
            .iter()
            .enumerate()
            .rev()
            .map(|(i, t)| (t, i))
            .collect();
        // Which coarse edge of the route each corridor edge belongs to (the first, in order).
        let mut corridor: HashMap<u32, usize> = HashMap::new();
        for r in &rows {
            let (Some(c), Some(f)) = (&r[ce], &r[fe]) else {
                continue;
            };
            let (Some(&i), Some(e)) = (route.get(c), edge_key(f).and_then(|k| fine.edge_id(k)))
            else {
                continue;
            };
            let slot = corridor.entry(e).or_insert(i);
            *slot = (*slot).min(i);
        }
        let (constrained, built) = match self.filtered(&fine, request)? {
            Some((c, built)) => (Some(c), built),
            None => (None, false),
        };
        let graph = constrained.as_ref().map_or(&fine.graph.graph, |c| &c.graph);
        let terms = |list: &[Term]| -> Vec<u32> {
            list.iter()
                .filter_map(|t| fine.graph.vertex_id(t))
                .collect()
        };
        let (sources, targets) = if request.function == PgrFunction::RouteHierarchical {
            let pick =
                |fine: &[Term], coarse: &[Term]| terms(if fine.is_empty() { coarse } else { fine });
            (
                pick(&request.fine_start_vids, &request.start_vids),
                pick(&request.fine_end_vids, &request.end_vids),
            )
        } else {
            (terms(&request.start_vids), terms(&request.end_vids))
        };
        let search = Instant::now();
        let mut in_corridor = vec![false; fine.graph.edges.len()];
        for &e in corridor.keys() {
            in_corridor[e as usize] = true;
        }
        let found = SPACES.with(|spaces| {
            let (a, _, _) = &mut *spaces.borrow_mut();
            if let Some(p) =
                dijkstra_between(graph, a, &sources, &targets, |e| in_corridor[e as usize])
            {
                return Some((p, true));
            }
            dijkstra_between(graph, a, &sources, &targets, |_| true).map(|p| (p, false))
        });
        let mut out = Rows::default();
        if let Some((path, inside)) = found
            && path.start_vid != path.end_vid
        {
            let coarse_of: HashMap<u32, Term> = corridor
                .iter()
                .map(|(&e, &i)| (e, coarse_edges[i].clone()))
                .collect();
            let extra = Extra {
                coarse: Some(&coarse_of),
                corridor: Some(inside),
                ..Extra::default()
            };
            let mut w = Writer::new(&fine, &fine.graph, columns, &[]);
            w.path(&mut out, &path, 1, 0.0, &extra);
        }
        stats.search = search.elapsed();
        stats.constraint = match &constrained {
            Some(c) if built => c.build,
            _ => Duration::ZERO,
        };
        stats.result_rows = out.len();
        *self.stats.lock_unpoisoned() = stats;
        Ok(out.into_vec())
    }
}

/// What a path's rows say beyond the path itself.
#[derive(Default)]
struct Extra<'a> {
    /// The departure time and whether to write times as `xsd:dateTime` (tt:routeAt).
    time: Option<(f64, bool)>,
    /// The coarse edge each fine edge refines (tt:routeHierarchical).
    coarse: Option<&'a HashMap<u32, Term>>,
    /// Whether the fine route stayed in the corridor.
    corridor: Option<bool>,
    /// The legs of a route over several vehicles (tt:routeStaged).
    legs: Option<&'a Legs<'a>>,
}

/// Which leg each step of a route is in, and with which vehicle.
struct Legs<'a> {
    /// Per step, the leg's number and the vehicle's index.
    steps: Vec<(i64, usize)>,
    vehicles: &'a [Term],
    /// What the rules say of the edges, by vehicle.
    grades: &'a [Option<&'a Grades>],
}

/// Writes paths as result rows, with edge and route geometries when asked for.
struct Writer<'a> {
    network: &'a Network,
    g: &'a InternedGraph<Term>,
    columns: &'a [Column],
    /// Where each point vertex (`withPoints`) lies on its edge.
    points: HashMap<u32, f64>,
    /// One row per path (only path-level columns were asked for) instead of one per step.
    per_path: bool,
    seq: i64,
    /// What the rules say of the edges, and add to their costs (#944).
    grades: Option<&'a Grades>,
}

impl<'a> Writer<'a> {
    fn new(
        network: &'a Network,
        g: &'a InternedGraph<Term>,
        columns: &'a [Column],
        points: &[(Term, u32, f64)],
    ) -> Self {
        let wants_geom = columns
            .iter()
            .any(|c| matches!(c, Column::Geom | Column::RouteGeom));
        let points = if wants_geom {
            points
                .iter()
                .filter_map(|(t, _, f)| Some((g.vertex_id(t)?, *f)))
                .collect()
        } else {
            HashMap::new()
        };
        let per_path = columns
            .iter()
            .any(|c| matches!(c, Column::RouteGeom | Column::RouteList))
            && columns.iter().all(|c| {
                matches!(
                    c,
                    Column::PathId
                        | Column::StartVid
                        | Column::EndVid
                        | Column::RouteGeom
                        | Column::RouteList
                        | Column::AggCost
                        | Column::Corridor
                )
            });
        Self {
            network,
            g,
            columns,
            points,
            per_path,
            seq: 0,
            grades: None,
        }
    }

    /// `p`, found on costs with penalties, with the costs of the edge set itself.
    fn own_costs(&self, p: Path) -> Path {
        match self.grades.and_then(|g| g.penalties.as_ref()) {
            Some(penalties) => self.without_penalties(p, |_| Some(penalties)),
            None => p,
        }
    }

    /// `p` with the costs of the edge set itself, where step `i` was found on costs with
    /// `penalties(i)`.
    fn without_penalties<'p>(
        &self,
        mut p: Path,
        penalties: impl Fn(usize) -> Option<&'p Vec<f64>>,
    ) -> Path {
        let mut agg = 0.0;
        for i in 0..p.steps.len() {
            let next = p.steps.get(i + 1).map(|s| s.node);
            let step = &mut p.steps[i];
            step.agg_cost = agg;
            if let (Some(edge), Some(next), Some(penalties)) = (step.edge, next, penalties(i)) {
                // The penalty raises all arcs of an edge alike: the cheapest is still the one.
                step.cost = self
                    .g
                    .graph
                    .arcs(step.node)
                    .filter(|&(head, _, e)| head == next && e == edge)
                    .map(|(_, cost, _)| cost)
                    .min_by(f64::total_cmp)
                    .unwrap_or(step.cost / (1.0 + penalties[edge as usize]));
            }
            agg += step.cost;
        }
        p
    }

    /// The geometry of edge `edge` from vertex `from` to vertex `to` (either end, or a point
    /// on it), oriented that way.
    fn oriented(&self, from: u32, to: u32, edge: u32) -> Option<(Vec<Coord>, Crs)> {
        let (line, crs) = geometry::line(self.network.geom(edge)?)?;
        let row = self.network.graph.rows[*self.network.edge_rows().get(edge as usize)? as usize];
        if row.source == row.target {
            return Some((line, crs));
        }
        let at = |v: u32| {
            if v == row.source {
                Some(0.0)
            } else if v == row.target {
                Some(1.0)
            } else {
                self.points.get(&v).copied()
            }
        };
        Some((geometry::substring(&line, at(from)?, at(to)?), crs))
    }

    fn route_geometry(&self, p: &Path) -> Option<Term> {
        let mut crs = None;
        let parts: Vec<Vec<Coord>> = p
            .steps
            .windows(2)
            .filter_map(|w| {
                let (line, c) = self.oriented(w[0].node, w[1].node, w[0].edge?)?;
                crs.get_or_insert(c);
                Some(line)
            })
            .collect();
        let g = geometry::merge(parts)?;
        Some(geometry::literal(&g, crs.as_ref().unwrap_or(&Crs::Crs84)))
    }

    fn path(&mut self, rows: &mut Rows, p: &Path, path_id: i64, route_offset: f64, x: &Extra) {
        // No use in the geometry of rows that will be dropped.
        if cancel::stopped() {
            return;
        }
        let g = self.g;
        let wants = |c: Column| {
            self.columns
                .iter()
                .any(|x| std::mem::discriminant(x) == std::mem::discriminant(&c))
        };
        let route_geom = if wants(Column::RouteGeom) {
            self.route_geometry(p)
        } else {
            None
        };
        let route_list = wants(Column::RouteList).then(|| {
            let items: Vec<String> = p
                .steps
                .iter()
                .filter_map(|s| s.edge)
                .map(|e| tables::list_item(&g.edges[e as usize]))
                .collect();
            Term::from(Literal::from(items.join(" ")))
        });
        if self.per_path {
            let cell = |c: &Column| -> Option<Term> {
                match c {
                    Column::PathId => Some(Literal::from(path_id).into()),
                    Column::StartVid => Some(g.vertices[p.start_vid as usize].clone()),
                    Column::EndVid => Some(g.vertices[p.end_vid as usize].clone()),
                    Column::RouteGeom => route_geom.clone(),
                    Column::RouteList => route_list.clone(),
                    Column::AggCost => Some(Literal::from(p.total_cost()).into()),
                    Column::Corridor => x.corridor.map(|b| Literal::from(b).into()),
                    _ => None,
                }
            };
            rows.push(self.columns.iter().map(cell).collect());
            return;
        }
        for (i, step) in p.steps.iter().enumerate() {
            self.seq += 1;
            let seq = self.seq;
            let next = p.steps.get(i + 1).map(|s| s.node);
            let leg = x.legs.map(|l| (l, l.steps[i]));
            let grades = match leg {
                Some((l, (_, vehicle))) => l.grades[vehicle],
                None => self.grades,
            };
            let cell = |c: &Column| -> Option<Term> {
                match c {
                    Column::Seq => Some(Literal::from(seq).into()),
                    Column::PathSeq => Some(Literal::from(i as i64 + 1).into()),
                    Column::PathId => Some(Literal::from(path_id).into()),
                    Column::StartVid => Some(g.vertices[p.start_vid as usize].clone()),
                    Column::EndVid => Some(g.vertices[p.end_vid as usize].clone()),
                    Column::Node => Some(g.vertices[step.node as usize].clone()),
                    Column::Edge => step.edge.map(|e| g.edges[e as usize].clone()),
                    Column::Cost => Some(Literal::from(step.cost).into()),
                    Column::AggCost => Some(Literal::from(step.agg_cost).into()),
                    Column::RouteAggCost => {
                        Some(Literal::from(route_offset + step.agg_cost).into())
                    }
                    Column::Geom => {
                        let (line, crs) = self.oriented(step.node, next?, step.edge?)?;
                        Some(geometry::line_literal(line, &crs))
                    }
                    Column::RouteGeom => route_geom.clone(),
                    Column::RouteList => route_list.clone(),
                    Column::Time => x.time.map(|(t, dt)| time::literal(t + step.agg_cost, dt)),
                    Column::CoarseEdge => x.coarse?.get(&step.edge?).cloned(),
                    Column::Corridor => x.corridor.map(|b| Literal::from(b).into()),
                    Column::Penalty => {
                        let sums = grades.and_then(|g| g.penalties.as_ref());
                        let penalty = step.edge.zip(sums).map_or(0.0, |(e, s)| s[e as usize]);
                        Some(Literal::from(step.cost * penalty).into())
                    }
                    Column::Result => {
                        let result = grades?.results[step.edge? as usize];
                        Some(Literal::from(result.name()).into())
                    }
                    Column::Leg => leg.map(|(_, (number, _))| Literal::from(number).into()),
                    Column::Vehicle => leg.map(|(l, (_, vehicle))| l.vehicles[vehicle].clone()),
                    Column::Pred | Column::Depth | Column::Component | Column::Size => None,
                }
            };
            rows.push(self.columns.iter().map(cell).collect());
        }
    }
}

/// An `f64` cost ordered by `total_cmp`, for sort keys.
#[derive(PartialEq)]
struct OrderedCost(f64);

impl Eq for OrderedCost {}

impl PartialOrd for OrderedCost {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OrderedCost {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// One-to-many shortest paths, on the contraction hierarchy when there is one.
fn shortest(
    graph: &tripletrail_routing::Graph,
    ch: Option<&Cch>,
    space: &mut SearchSpace,
    ch_space: &mut CchSpace,
    source: u32,
    targets: &[u32],
) -> Vec<Option<Path>> {
    match ch {
        Some(ch) => cch_dijkstra(ch, ch_space, source, targets),
        None => dijkstra(graph, space, source, targets),
    }
}

/// The variables and rows of an evaluated sub-select.
type SelectRows = (Vec<Variable>, Vec<Vec<Option<Term>>>);

/// A restriction being assembled from per-position rows: cost and `(seq, edge)` steps.
type Sequence = (f64, Vec<(f64, Option<u32>)>);

thread_local! {
    static SPACES: RefCell<(SearchSpace, SearchSpace, CchSpace)> =
        RefCell::new((SearchSpace::new(), SearchSpace::new(), CchSpace::new()));
}

#[derive(Debug, Clone, Copy)]
enum Column {
    Seq,
    PathSeq,
    StartVid,
    EndVid,
    Node,
    Edge,
    Cost,
    AggCost,
    Pred,
    /// The number of edges from the start (pgr_drivingDistance).
    Depth,
    PathId,
    RouteAggCost,
    Component,
    /// The number of vertices of the component. Without `pgr:node`, the component functions
    /// give one row per component.
    Size,
    /// The edge's geometry, oriented the way the path runs.
    Geom,
    /// The whole route's geometry.
    RouteGeom,
    /// The route's edges, in order, separated by spaces.
    RouteList,
    /// The time a vertex is reached (tt:routeAt).
    Time,
    /// The coarse edge a fine edge refines (tt:routeHierarchical).
    CoarseEdge,
    /// Whether the fine route stayed in the corridor.
    Corridor,
    /// What the rules add to the step's cost (#944).
    Penalty,
    /// The worst that a rule says of the step's edge.
    Result,
    /// The leg of the route (tt:routeStaged), from 1, and its vehicle.
    Leg,
    Vehicle,
}

/// The names of the result columns ([`Column::parse`]), for suggestions.
const COLUMNS: [&str; 30] = [
    "seq",
    "path_seq",
    "start_vid",
    "from_v",
    "end_vid",
    "node",
    "edge",
    "cost",
    "agg_cost",
    "pred",
    "depth",
    "path_id",
    "route_agg_cost",
    "component",
    "size",
    "component_size",
    "geom",
    "route_geom",
    "routeGeometry",
    "route_geometry",
    "route_list",
    "routeAsList",
    "route_as_list",
    "time",
    "coarse_edge",
    "corridor",
    "penalty",
    "result",
    "leg",
    "vehicle",
];

impl Column {
    fn parse(name: &str, function: PgrFunction) -> Result<Self, PgrError> {
        let c = match name {
            "seq" => Self::Seq,
            "path_seq" => Self::PathSeq,
            "start_vid" | "from_v" => Self::StartVid,
            "end_vid" => Self::EndVid,
            "node" => Self::Node,
            "edge" => Self::Edge,
            "cost" => Self::Cost,
            "agg_cost" => Self::AggCost,
            "pred" => Self::Pred,
            "depth" => Self::Depth,
            "path_id" => Self::PathId,
            "route_agg_cost" => Self::RouteAggCost,
            "component" => Self::Component,
            "size" | "component_size" => Self::Size,
            "geom" => Self::Geom,
            "route_geom" | "routeGeometry" | "route_geometry" => Self::RouteGeom,
            "route_list" | "routeAsList" | "route_as_list" => Self::RouteList,
            "time" => Self::Time,
            "coarse_edge" => Self::CoarseEdge,
            "corridor" => Self::Corridor,
            "penalty" => Self::Penalty,
            "result" => Self::Result,
            "leg" => Self::Leg,
            "vehicle" => Self::Vehicle,
            _ => {
                // The nearest column, or a parameter given a variable by mistake (#467).
                let near = tripletrail_store::names::nearest(name, COLUMNS).or_else(|| {
                    tripletrail_store::names::nearest(name, crate::request::PARAMETERS)
                });
                return Err(PgrError::Request(match near {
                    Some(near) => {
                        format!(
                            "unknown result column {name}; did you mean {}?",
                            written(near)
                        )
                    }
                    None => format!("unknown result column {name}"),
                }));
            }
        };
        let components = matches!(
            function,
            PgrFunction::ConnectedComponents | PgrFunction::StrongComponents
        );
        if matches!(c, Self::Size) && !components {
            return Err(PgrError::Request(format!(
                "{} is a result column of the component functions only",
                written(name)
            )));
        }
        if matches!(c, Self::Depth) && function != PgrFunction::DrivingDistance {
            return Err(PgrError::Request(format!(
                "{} is a result column of the driving distances, the searches and the spanning \
                 trees from a root only",
                written(name)
            )));
        }
        if matches!(c, Self::Leg | Self::Vehicle) && function != PgrFunction::RouteStaged {
            let elsewhere = match c {
                Self::Vehicle => "; elsewhere it takes a vehicle, or a variable that has values",
                _ => "",
            };
            return Err(PgrError::Request(format!(
                "{} is a result column of tt:{ROUTE_STAGED} only{elsewhere}",
                written(name)
            )));
        }
        if matches!(c, Self::Penalty | Self::Result) {
            if function.takes_penalties() {
                return Ok(c);
            }
            return Err(PgrError::Request(format!(
                "{} is a result column of tt:route, pgr_dijkstra, pgr_dijkstraVia, pgr_KSP, \
                 tt:alternativeRoutes and tt:routeStaged only",
                written(name)
            )));
        }
        let special = matches!(c, Self::Time | Self::CoarseEdge | Self::Corridor);
        let ok = match function {
            PgrFunction::Isochrone => {
                matches!(c, Self::Seq | Self::StartVid | Self::Geom | Self::AggCost)
            }
            PgrFunction::RouteAt => !matches!(
                c,
                Self::Pred
                    | Self::PathId
                    | Self::RouteAggCost
                    | Self::Component
                    | Self::CoarseEdge
                    | Self::Corridor
            ),
            PgrFunction::RouteHierarchical | PgrFunction::Refine => !matches!(
                c,
                Self::Pred | Self::PathId | Self::RouteAggCost | Self::Component | Self::Time
            ),
            _ if special => false,
            f if f.is_cost() => matches!(c, Self::StartVid | Self::EndVid | Self::AggCost),
            PgrFunction::Kruskal | PgrFunction::Prim => {
                matches!(c, Self::Seq | Self::Edge | Self::Cost | Self::AggCost)
            }
            PgrFunction::DijkstraNear => {
                !matches!(c, Self::Pred | Self::RouteAggCost | Self::Component)
            }
            PgrFunction::DrivingDistance => !matches!(
                c,
                Self::PathSeq
                    | Self::EndVid
                    | Self::PathId
                    | Self::RouteAggCost
                    | Self::Component
                    | Self::RouteGeom
                    | Self::RouteList
            ),
            PgrFunction::Ksp
            | PgrFunction::AlternativeRoutes
            | PgrFunction::TurnRestrictedPath
            | PgrFunction::EdgeDisjointPaths
            | PgrFunction::HawickCircuits => {
                !matches!(c, Self::Pred | Self::RouteAggCost | Self::Component)
            }
            PgrFunction::DijkstraVia | PgrFunction::TrspVia => {
                !matches!(c, Self::Pred | Self::Component)
            }
            PgrFunction::ConnectedComponents | PgrFunction::StrongComponents => {
                matches!(c, Self::Seq | Self::Component | Self::Node | Self::Size)
            }
            PgrFunction::ArticulationPoints => matches!(c, Self::Seq | Self::Node),
            PgrFunction::Bridges => matches!(c, Self::Seq | Self::Edge),
            _ => !matches!(
                c,
                Self::Pred | Self::PathId | Self::RouteAggCost | Self::Component
            ),
        };
        if ok {
            Ok(c)
        } else {
            Err(PgrError::Request(format!(
                "{} is not a result column of this function",
                written(name)
            )))
        }
    }
}

impl ServiceHandler for PgrService {
    type Error = PgrError;

    fn handle(
        &self,
        pattern: &GraphPattern,
        _base_iri: Option<&Iri<String>>,
    ) -> Result<QuerySolutionIter<'static>, PgrError> {
        // The query's LIMIT, passed in for a report (see [`crate::takes_limit`]).
        let limited = match pattern {
            GraphPattern::Slice {
                inner,
                start,
                length: Some(length),
            } => Request::parse(inner)
                .ok()
                .filter(|r| r.function == PgrFunction::CompatibilityReport)
                .map(|mut r| {
                    r.limit = Some(start.saturating_add(*length));
                    r
                }),
            _ => None,
        };
        let (variables, solutions) = self.within_limits(|| match limited {
            Some(request) => self.answer_request(&self.on_data_graph(request)?),
            None => self.answer_bound(pattern),
        })?;
        Ok(QuerySolutionIter::new(
            variables,
            solutions.into_iter().map(Ok::<_, QueryEvaluationError>),
        ))
    }
}

/// The most vehicles of one `tt:routeStaged` call.
const MAX_STAGED: usize = 16;

/// The vertex parameters that take a variable bound around the call (#785). Not `pgr:via`:
/// its vertices are the route itself, in order, so a row of values has no via of its own.
/// And `tt:vehicle` (#952): one run per vehicle.
const BOUND_PARAMETERS: [&str; 5] = ["start_vid", "root_vid", "root_vertex", "end_vid", "vehicle"];

impl PgrService {
    /// The answers of the request in `pattern`, its vertex parameters given as variables bound
    /// by a `VALUES` block or a sub-select in it (see [`bound`]) taken as their values: one
    /// run for all of them, joined with the rows of values.
    fn answer_bound(
        &self,
        pattern: &GraphPattern,
    ) -> Result<(Arc<[Variable]>, Vec<QuerySolution>), PgrError> {
        let iris: Vec<String> = BOUND_PARAMETERS
            .iter()
            .flat_map(|p| [TT, PGR, RAIL].map(|ns| format!("{ns}{p}")))
            .collect();
        let iris: Vec<&str> = iris.iter().map(String::as_str).collect();
        let parameters = bound::parameter_variables(pattern, &iris);
        let (rest, mut bindings) = bound::take(pattern, &parameters);
        // Vehicles given in the query, for a variable nothing else binds: each of them (#942).
        let vehicle = [TT, PGR, RAIL].map(|ns| format!("{ns}vehicle"));
        // All of them run together in tt:routeStaged, where tt:vehicle is a result (#947).
        let per_vehicle = !bound::asks_for(pattern, ROUTE_STAGED);
        if per_vehicle
            && let Some((_, v)) =
                bound::parameter_triples(&rest, &vehicle.each_ref().map(String::as_str)).first()
            && !bindings.binds(v)
            && let Some(given) = bound::named_vehicles(&rest)
        {
            let (variables, rows) = self.select(&given)?;
            let named = Variable::new_unchecked("vehicle");
            let vehicles = bound::Table { variables, rows }.values_of(&named);
            bindings.values.push(bound::Table {
                variables: vec![v.clone()],
                rows: vehicles.into_iter().map(|t| vec![Some(t)]).collect(),
            });
        }
        if bindings.values.is_empty() && bindings.selects.is_empty() {
            return self.answer(pattern);
        }
        let mut tables = bindings.values;
        for select in &bindings.selects {
            let (variables, rows) = self.select(select)?;
            tables.push(bound::Table { variables, rows });
        }
        let tables = bound::Tables::new(tables);
        if tables.is_empty() {
            // No values: no routes, and no search.
            return Ok((tables.variables().into(), Vec::new()));
        }
        // A request complete without the values (its vertices given as constants, or a
        // function that takes none): the variables are result columns, as they were before
        // #785, and the values only keep the rows they join with.
        if Request::parse(&rest).is_ok() {
            let (variables, rows) = self.answer(&rest)?;
            return Ok(tables.join(&variables, rows));
        }
        let mut triples = bound::parameter_triples(&rest, &iris);
        triples.retain(|(p, _)| per_vehicle || local_name(p.as_str()) != Some("vehicle"));
        let bound_one = |names: &[&str]| {
            triples.iter().find(|(p, v)| {
                local_name(p.as_str()).is_some_and(|l| names.contains(&l)) && tables.binds(v)
            })
        };
        // A vehicle variable (#952): one run per vehicle, each with the rows of values of that
        // vehicle (and the other parameters as they bind them).
        if let Some((_, v)) = bound_one(&["vehicle"]) {
            let mut variables = None;
            let mut all = Vec::new();
            let bound = tables.variables();
            let (vehicles, others) = tables.groups(v);
            for (vehicle, rows) in vehicles {
                let mut pattern = bound::substitute(&rest, v, &vehicle);
                for values in bound::values_without(&rows, v)
                    .into_iter()
                    .chain(others.blocks())
                {
                    pattern = GraphPattern::Join {
                        left: Box::new(pattern),
                        right: Box::new(values),
                    };
                }
                let (vars, answers) = self.answer_bound(&pattern)?;
                let (vars, answers) = bound::join(&vars, answers, &rows);
                let (vars, answers) = others.join(&vars, answers);
                variables = Some(vars);
                all.extend(answers);
            }
            let variables = variables.unwrap_or_else(|| bound.into());
            return Ok((variables, all));
        }
        // A start and an end variable bound together are pairs: one search per start, for its
        // own ends only, rather than every start to every end and the pairs picked after.
        if let (Some((sp, sv)), Some((ep, ev))) = (
            bound_one(&["start_vid", "root_vid", "root_vertex"]),
            bound_one(&["end_vid"]),
        ) && tables.are_pairs(sv, ev)
        {
            let bound = tables.variables();
            let mut variables = None;
            let mut all = Vec::new();
            let mut searched = 0;
            // The paths of pgr_KSP are numbered on from one start to the next.
            let mut paths_before = 0;
            for mut pairs in tables.pairs(sv, ev) {
                let ends = std::mem::take(&mut pairs.ends);
                let mut constants = vec![bound::triple(sp, pairs.start.clone())];
                constants.extend(ends.into_iter().map(|e| bound::triple(ep, e)));
                let mut request = Request::parse(&GraphPattern::Join {
                    left: Box::new(rest.clone()),
                    right: Box::new(GraphPattern::Bgp {
                        patterns: constants,
                    }),
                })?;
                request.paths_before = paths_before;
                let request = self.on_data_graph(request)?;
                let (vars, rows) = self.answer_request(&request)?;
                if request.function == PgrFunction::Ksp
                    && let Some((_, number)) = request.outputs.iter().find(|o| o.0 == "path_id")
                    && let Some(Term::Literal(last)) = rows.last().and_then(|r| r.get(number))
                {
                    paths_before = last.value().parse().unwrap_or(paths_before);
                }
                searched += rows.len();
                // With its own rows only: all of them once per start took ever longer (#2205).
                let (vars, rows) = pairs.join(&vars, rows);
                variables = Some(vars);
                all.extend(rows);
            }
            // The rows the searches made, over all starts.
            self.stats.lock_unpoisoned().result_rows = searched;
            let variables = variables.unwrap_or_else(|| bound.into());
            return Ok((variables, all));
        }
        // Each parameter variable's values as constants of the same parameter; the variable
        // stays, as the result column that binds it to each row's vertex.
        let mut constants = Vec::new();
        for (predicate, variable) in &triples {
            for value in tables.values_of(variable) {
                constants.push(bound::triple(predicate, value));
            }
        }
        let (variables, rows) = self.answer(&GraphPattern::Join {
            left: Box::new(rest),
            right: Box::new(GraphPattern::Bgp {
                patterns: constants,
            }),
        })?;
        Ok(tables.join(&variables, rows))
    }

    fn answer(
        &self,
        pattern: &GraphPattern,
    ) -> Result<(Arc<[Variable]>, Vec<QuerySolution>), PgrError> {
        self.answer_request(&self.on_data_graph(Request::parse(pattern)?)?)
    }

    /// `request` with the default graph of the calling query's dataset as its
    /// `tt:data_graph`, when it checks shapes and names none (#2033).
    fn on_data_graph(&self, mut request: Request) -> Result<Request, PgrError> {
        let checks = request.shapes.is_some()
            || request.vehicle.is_some()
            || request.vehicle_values.is_some()
            || matches!(
                request.function,
                PgrFunction::CompatibilityShapes | PgrFunction::ShaclRules
            );
        if self.limited || !checks || request.data_graph.is_some() {
            return Ok(request);
        }
        match self
            .dataset
            .as_ref()
            .and_then(QueryDataset::default_graph_graphs)
        {
            None | Some([GraphName::DefaultGraph]) => {}
            Some([GraphName::NamedNode(g)]) => request.data_graph = Some(g.clone()),
            Some(_) => {
                return Err(PgrError::Request(
                    "shapes are checked on one graph: with several graphs in FROM or USING, or \
                     none, name it with tt:data_graph"
                        .into(),
                ));
            }
        }
        Ok(request)
    }

    fn answer_request(
        &self,
        request: &Request,
    ) -> Result<(Arc<[Variable]>, Vec<QuerySolution>), PgrError> {
        let ran = if request.vehicle_values.is_none() && request.rule_choice.is_none() {
            self.run_and_explain(request)
        } else {
            let mut request = request.clone();
            // Those of tt:routeStaged are of several vehicles (see [`Self::run_staged`]).
            if let Some(values) = &request.vehicle_values
                && request.function != PgrFunction::RouteStaged
            {
                let (variables, rows) = self.select(values)?;
                request.give(&variables, &rows)?;
            }
            if let Some(rules) = &request.rule_choice {
                let (variables, rows) = self.select(rules)?;
                request.choose(&variables, rows)?;
            }
            self.run_and_explain(&request)
        };
        // A stopped algorithm returns what it had so far: never answer with that.
        if cancel::stopped_now() {
            return Err(PgrError::Cancelled);
        }
        ran
    }

    /// [`PgrService::run`], and why there are no rows when somebody asks.
    fn run_and_explain(
        &self,
        request: &Request,
    ) -> Result<(Arc<[Variable]>, Vec<QuerySolution>), PgrError> {
        let answer = self.run(request)?;
        if answer.1.is_empty()
            && !cancel::stopped_now()
            && let Some(notes) = tripletrail_geo::mixed_crs_notes()
            && notes.asks_why_empty()
        {
            for reason in self.why_empty(request)? {
                notes.note_empty_call(reason);
            }
        }
        Ok(answer)
    }

    /// Why `request` has no rows (#2235): its edges have none, a start or an end is not in the
    /// network, or there is no way between them. Nothing when it is none of these.
    fn why_empty(&self, request: &Request) -> Result<Vec<EmptyCall>, PgrError> {
        const EXAMPLES: usize = 3;
        let function = request.function;
        if request.edges.is_none()
            || function.is_topology()
            || matches!(
                function,
                // Their starts and ends may be on another level of the network.
                PgrFunction::RouteHierarchical | PgrFunction::Refine
            )
        {
            return Ok(Vec::new());
        }
        let (network, _) = self.network(request)?;
        if network.graph.rows.is_empty() {
            return Ok(vec![EmptyCall {
                kind: "edges-empty",
                about: match &request.edges {
                    Some(EdgeSource::Network(iri)) => format!("tt:network {iri}"),
                    _ => "the edges query".to_owned(),
                },
                message: "The network has no edges: its edges query gives no rows with an ?id, \
                          a ?source and a ?target"
                    .to_owned(),
                examples: Vec::new(),
            }]);
        }
        let augmented;
        let g = match &request.points {
            Some(pattern) => {
                let points = self.points(&network, pattern)?;
                augmented = network.graph.with_points(&points, request.directed);
                &augmented
            }
            None => &network.graph,
        };
        let mut reasons = Vec::new();
        for (kind, what, terms) in [
            ("start-not-in-network", "start", &request.start_vids),
            ("end-not-in-network", "end", &request.end_vids),
            ("via-not-in-network", "via", &request.vias),
        ] {
            let mut missing = terms.iter().filter(|t| g.vertex_id(t).is_none());
            let Some(first) = missing.next() else {
                continue;
            };
            let others = match missing.count() {
                0 => String::new(),
                n => format!(" (nor {n} more of the {} given)", terms.len()),
            };
            reasons.push(EmptyCall {
                kind,
                about: first.to_string(),
                message: format!(
                    "The {what} {first} is not in the network: it is not the ?source or ?target \
                     of any edge{others}. The examples are vertices of the network"
                ),
                examples: g
                    .vertices
                    .iter()
                    .take(EXAMPLES)
                    .map(Term::to_string)
                    .collect(),
            });
        }
        if let Some(reason) = self.no_way(request, &network, g)? {
            reasons.push(reason);
        }
        Ok(reasons)
    }

    /// The first start and end in the network of `request` without a way between them.
    fn no_way(
        &self,
        request: &Request,
        network: &Network,
        g: &InternedGraph<Term>,
    ) -> Result<Option<EmptyCall>, PgrError> {
        // The report's own route takes no account of the rules.
        let filtered = match request.function {
            PgrFunction::CompatibilityReport => None,
            _ => self.filtered(network, request)?.map(|(c, _)| c),
        };
        let left_out: &[bool] = filtered.as_ref().map_or(&[], |c| &c.disabled);
        let pair = if request.function.is_via() || !request.vias.is_empty() {
            request.vias.windows(2).find_map(|w| {
                let (s, t) = (g.vertex_id(&w[0])?, g.vertex_id(&w[1])?);
                (s != t
                    && !matches!(
                        fewest_left_out(&g.graph, left_out, None, s, &[t]).pop(),
                        Some(Some(crossed)) if crossed.is_empty()
                    ))
                .then_some((s, t))
            })
        } else {
            let known = |terms: &[Term]| terms.iter().find_map(|t| g.vertex_id(t));
            known(&request.start_vids).and_then(|s| {
                let mut ends = request.end_vids.iter().filter_map(|t| g.vertex_id(t));
                ends.find(|t| *t != s).map(|t| (s, t))
            })
        };
        let Some((s, t)) = pair else {
            return Ok(None);
        };
        let crossed = fewest_left_out(&g.graph, left_out, None, s, &[t])
            .pop()
            .flatten();
        let (from, to) = (&g.vertices[s as usize], &g.vertices[t as usize]);
        let message = match crossed {
            // There is a way: something else of the call leaves it out.
            Some(crossed) if crossed.is_empty() => return Ok(None),
            Some(_) => format!(
                "{from} and {to} are in the network, but every way from the first to the second \
                 has an edge that tt:constraint, tt:shapes or tt:vehicle leaves out: \
                 tt:routeBlockers names these edges"
            ),
            None => {
                let parts = connected_components(&g.graph);
                if request.directed && parts[s as usize] == parts[t as usize] {
                    format!(
                        "{from} and {to} are in the network, but there is no way from the first \
                         to the second in the direction of the edges: pgr:directed false lets a \
                         route take each edge both ways"
                    )
                } else {
                    format!("{from} and {to} are in the network, but there is no way between them")
                }
            }
        };
        Ok(Some(EmptyCall {
            kind: "no-way-between",
            about: format!("{from} to {to}"),
            message,
            examples: Vec::new(),
        }))
    }

    /// Runs `f`, whose algorithms stop once the query is cancelled or what they found takes
    /// more than the query's memory limit, and says which it was.
    fn within_limits<T>(&self, f: impl FnOnce() -> Result<T, PgrError>) -> Result<T, PgrError> {
        match held::within_limits(self.cancellation.as_ref(), f) {
            Ok(ran) => ran,
            Err(Ended::Cancelled) => Err(PgrError::Cancelled),
            Err(Ended::Memory(limit)) => Err(PgrError::Memory(limit)),
        }
    }
}

#[cfg(test)]
mod edge_set_keys {
    use super::edge_set_key;
    use spargebra::algebra::GraphPattern;
    use spargebra::{Query, SparqlParser};

    fn key(where_: &str) -> String {
        let q = format!("PREFIX ex: <http://example.com/> SELECT * WHERE {{ {where_} }}");
        let Query::Select { pattern, .. } = SparqlParser::new().parse_query(&q).unwrap() else {
            panic!()
        };
        let pattern: GraphPattern = pattern;
        edge_set_key(&pattern)
    }

    #[test]
    fn the_same_text_gives_the_same_key() {
        for q in [
            "?id ex:from ?s ; ex:to ?t ; ex:vendor/ex:country ?c",
            "?id ex:from ?s ; ex:to ?t ; ex:vendor [ ex:country ?c ]",
            "?id ex:from ?s ; ex:to ?t ; ex:a/ex:b/ex:c ?c FILTER(?c < 3 && ?c > 1)",
            "?id ex:from ?s ; ex:to ?t . [] ex:p ?id",
        ] {
            assert_eq!(key(q), key(q), "{q}");
        }
        // As the evaluator hands a SERVICE pattern over: its blank nodes as variables of 32
        // hex digits.
        let hex = |a: &str, b: &str| key(&format!("?id ex:p ?{a} . ?{a} ex:q ?{b} . ?{b} ex:r ?c"));
        assert_eq!(
            hex(
                "85ed8e76bf6413c0a5b2041757d6f0a6",
                "0123456789abcdef0123456789abcdef"
            ),
            // Without its leading zero.
            hex(
                "c3cb03de135e78d7e600dac6b3a59799",
                "314556bf636c04f99f2de068027d22c"
            ),
        );
        // Other variables keep their names, short hex ones too.
        assert_ne!(key("?id ex:p ?a"), key("?id ex:p ?b"));
        assert_ne!(key("?id ex:p ?cafe"), key("?id ex:p ?beef"));
    }

    #[test]
    fn different_edge_sets_get_different_keys() {
        let pairs = [
            ("?id ex:vendor/ex:country ?c", "?id ex:vendor/ex:region ?c"),
            ("?id ex:vendor/ex:country ?c", "?id ex:owner/ex:country ?c"),
            // Which blank node sits where.
            (
                "?id ex:p [ ex:q ?c ] ; ex:r [ ex:s ?d ]",
                "?id ex:p [ ex:q ?d ] ; ex:r [ ex:s ?c ]",
            ),
            (
                "?id ex:p [ ex:q ?c ; ex:r ?d ]",
                "?id ex:p [ ex:q ?c ] ; ex:p [ ex:r ?d ]",
            ),
            // Text that looks like a blank node inside a literal or an IRI is left alone.
            (r#"?id ex:p "_:x""#, r#"?id ex:p "_:y""#),
            (
                "?id ex:p <http://example.com/_:x>",
                "?id ex:p <http://example.com/_:y>",
            ),
        ];
        for (a, b) in pairs {
            assert_ne!(key(a), key(b), "{a} | {b}");
        }
    }
}

#[cfg(test)]
mod suggestions {
    /// The names `from`..`to` of `source` match in arms (`"a" | "b" =>`).
    fn arms(source: &str, from: &str, to: &str) -> Vec<String> {
        let start = source.find(from).expect("start");
        let end = start + source[start..].find(to).expect("end");
        source[start..end]
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with('"') && l.contains("=>"))
            .flat_map(|l| {
                l.split("=>")
                    .next()
                    .unwrap_or_default()
                    .split('|')
                    .map(|n| n.trim().trim_matches('"').to_owned())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Every name a parameter or result column arm matches is in [`crate::request::PARAMETERS`]
    /// or [`super::COLUMNS`], so that a misspelt one is offered it (#467).
    #[test]
    fn suggestions_cover_every_name() {
        // Values of tt:engine and tt:unknown, not parameters.
        let values = ["ch", "cch", "dijkstra", "pass", "fail"];
        let parameters = arms(
            include_str!("request.rs"),
            "for (predicate, object) in triples",
            "let mut edges = None",
        );
        assert!(parameters.len() > 40, "{parameters:?}");
        for name in parameters {
            if !values.contains(&name.as_str()) {
                assert!(
                    crate::request::PARAMETERS.contains(&name.as_str()),
                    "{name}"
                );
            }
        }
        let columns = arms(
            include_str!("service.rs"),
            "fn parse(name: &str, function: PgrFunction)",
            "let components",
        );
        assert!(columns.len() > 20, "{columns:?}");
        for name in columns {
            assert!(super::COLUMNS.contains(&name.as_str()), "{name}");
        }
    }
}
