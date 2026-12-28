//! Checking focus nodes against compiled shapes.

use crate::ShaclError;
use crate::graph::DataGraph;
use crate::path::{Path, dedup, well_formed_list};
use crate::report::{
    Checked, ShapeCount, ValidationResult, core_component, fill_messages, template_names, term_hash,
};
use crate::shapes::{
    Component, KIND_BLANK, KIND_IRI, KIND_LITERAL, KIND_TRIPLE, Shape, ShapeId, Shapes, Target,
};
use crate::sparql::{Bindings, Evaluator, QueryData, Runner, plain_evaluator, var};
use crate::value::{compare, has_datatype, lang_matches, string_of};
use crate::vocab::{rdf, rdfs, sh};
use oxigraph::model::{BaseDirection, Graph, NamedNode, NamedOrBlankNode, Term, Triple};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::{Borrow, Cow};
use std::cell::{Cell, OnceCell, RefCell};
use std::cmp::Ordering;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tripletrail_store::TermId;

/// How deep the results of nested shapes are explained (`sh:detail`) and their nodes counted.
const MAX_DEPTH: usize = 64;

/// How many calls of [`Validator::stopped`] go by between two questions to the evaluator.
const ASK_EVERY: u32 = 64;

/// The nested checks of one focus node from which on their answers are kept.
const REMEMBER_FROM: usize = 4096;

/// The most answers kept for one focus node.
const MAX_REMEMBERED: usize = 1 << 20;

#[path = "validate_ids.rs"]
mod ids;
#[path = "validate_listed.rs"]
mod listed;

use listed::{At, Listed, Node};

/// About how many results [`Validator::report`] gives as `sh:detail` of one focus node's
/// results against one targeted shape, at every depth together: once this many are found, no
/// more nested shapes are explained, though the results already being written are kept (a
/// wide `sh:or` over deep shapes would otherwise grow the report exponentially).
pub const MAX_DETAILS: usize = 1000;

/// Focus nodes (or focus and value node pairs) bound per SHACL-SPARQL query at most.
pub(crate) const SPARQL_BATCH: usize = 4096;

/// As [`SPARQL_BATCH`], for a query on the evaluator's own store
/// ([`Runner::select_constraint`], #1706): its engine may read a whole predicate for each query,
/// so fewer, larger ones cost less.
const STORE_BATCH: usize = 262_144;

/// Checks focus nodes against [`Shapes`], reading a data graph. Keeps caches (subclass
/// lookups, SPARQL results and targets), so make one per thread and reuse it for many nodes.
///
/// SHACL-SPARQL constraints run one query per focus node when checked one by one; call
/// [`Validator::prefetch`] (or [`Validator::prefetch_for`]) with a batch of focus nodes first
/// to check them all with one query per constraint. A query that fails makes its focus nodes
/// fail; [`Validator::take_error`] tells why.
/// The results of failing focus nodes of SPARQL checks: `(sh:value, sh:resultPath)`.
/// Per SPARQL check and focus node, its results: `sh:value`, `sh:resultPath`, and the
/// bindings its messages are filled in from.
type SparqlResults = RefCell<FxHashMap<(u32, Term), Vec<SparqlRow>>>;
type SparqlRow = (Option<Term>, Option<Path>, Vec<(String, Term)>);
/// The values of a node for each property of `sh:uniqueValuesFor`, sorted.
type UniqueKey = Vec<Vec<Term>>;
/// How many target nodes have each [`UniqueKey`], per shape and `sh:uniqueValuesFor` properties.
type UniqueCounts = FxHashMap<(u32, Vec<NamedNode>), Rc<FxHashMap<UniqueKey, usize>>>;

pub struct Validator<'a> {
    shapes: &'a Shapes,
    data: &'a dyn DataGraph,
    /// Where targets find their focus nodes, when not the whole data graph (#91): the rest of
    /// the data graph is read (`sh:class`, SPARQL constraints, paths) but gives no focus nodes.
    focus_graph: Option<&'a dyn DataGraph>,
    evaluator: &'a dyn Evaluator,
    shapes_graph: Option<(&'a NamedNode, &'a dyn DataGraph)>,
    /// With rules: the data graph is the evaluator's data graph and these inferred triples
    /// (see [`Evaluator::focus_nodes_native`]).
    inferred: Option<&'a [oxigraph::model::Triple]>,
    /// `(class, superclass)` -> whether the first is a subclass of the second.
    subclass: RefCell<FxHashMap<(Term, Term), bool>>,
    /// `(SPARQL check, focus node)` -> whether the focus node passes it.
    sparql: RefCell<FxHashMap<(u32, Term), bool>>,
    /// `(SPARQL check, focus node)` -> the results of a focus node that fails it
    /// (`sh:value`, `sh:resultPath`), kept from the query that checked it.
    sparql_results: SparqlResults,
    /// The focus nodes of SPARQL-based targets.
    targets: RefCell<FxHashMap<u32, Rc<FxHashSet<Term>>>>,
    /// For `sh:uniqueValuesFor`: per shape and properties, how many of the shape's target
    /// nodes have each combination of values.
    unique_keys: RefCell<UniqueCounts>,
    /// Per targeted shape, the time [`Validator::report`] took on its focus nodes (#938).
    times: RefCell<FxHashMap<u32, Duration>>,
    /// The focus nodes [`Validator::report`] checked, by targeted shape.
    focused: RefCell<FxHashMap<u32, usize>>,
    /// For `sh:uniqueValuesFor`: the target nodes of a shape in the whole data graph.
    all_targets: RefCell<FxHashMap<u32, Rc<FxHashSet<Term>>>>,
    /// Few nodes are judged ([`Validator::judge_few`]): `sh:uniqueValuesFor` looks up the
    /// nodes that share a value rather than counting the values of every target.
    few: Cell<bool>,
    error: RefCell<Option<ShaclError>>,
    /// The run was cancelled: every check fails until [`Validator::take_error`].
    halted: Cell<bool>,
    /// Counts the calls of [`Validator::stopped`].
    steps: Cell<u32>,
    /// The nested checks made for the focus node at hand.
    nested: Cell<usize>,
    /// [`REMEMBER_FROM`]; tests set another.
    pub(crate) remember_from: usize,
    /// `(node, shape)` -> whether it conforms, for the focus node at hand, once it took many
    /// nested checks ([`Validator::remembers`]).
    known: RefCell<FxHashMap<(Node, ShapeId), bool>>,
    /// The checks of recursive and deeply nested shapes.
    listed: RefCell<Listed>,
    /// How many property shapes were explained for the focus node at hand, and which, by node,
    /// shape and whether as a detail, once they were many.
    explained: Cell<usize>,
    explained_once: RefCell<FxHashSet<(Term, u32, bool)>>,
    /// Per shape, its path and constants as ids, when the data graph is read by ids (#711).
    id_plans: RefCell<Vec<Option<Rc<ids::IdPlan>>>>,
    /// `(class, superclass)` ids -> whether the first is a subclass of the second.
    id_subclass: RefCell<FxHashMap<(TermId, TermId), bool>>,
    /// The ids of `rdf:type` and `rdfs:subClassOf`, once looked up.
    id_vocab: [OnceCell<Option<TermId>>; 2],
    /// The shapes with targets, and those the data graph names with `sh:shape` (SHACL 1.2),
    /// once looked up.
    targeted: OnceCell<Vec<ShapeId>>,
    /// Whether the data graph has `sh:shape` triples, once looked up.
    names_shapes: OnceCell<bool>,
}

/// What a match of `sh:pattern` asks the run.
struct PatternWatch<'a> {
    stops: &'a dyn Fn() -> bool,
    refused: RefCell<Option<String>>,
}

impl spareval::Watch for PatternWatch<'_> {
    fn stops(&self) -> bool {
        (self.stops)()
    }

    fn refuse(&self, why: String) {
        self.refused.replace(Some(why));
    }
}

impl<'a> Validator<'a> {
    pub fn new(shapes: &'a Shapes, data: &'a dyn DataGraph) -> Self {
        static PLAIN: fn() -> oxigraph::sparql::SparqlEvaluator = plain_evaluator;
        Self {
            shapes,
            data,
            focus_graph: None,
            evaluator: &PLAIN,
            shapes_graph: None,
            inferred: None,
            subclass: RefCell::default(),
            sparql: RefCell::default(),
            sparql_results: RefCell::default(),
            targets: RefCell::default(),
            unique_keys: RefCell::default(),
            all_targets: RefCell::default(),
            times: RefCell::default(),
            few: Cell::new(false),
            focused: RefCell::default(),
            error: RefCell::default(),
            halted: Cell::new(false),
            steps: Cell::new(0),
            nested: Cell::new(0),
            remember_from: REMEMBER_FROM,
            known: RefCell::default(),
            listed: RefCell::default(),
            explained: Cell::new(0),
            explained_once: RefCell::default(),
            id_plans: RefCell::default(),
            id_subclass: RefCell::default(),
            id_vocab: Default::default(),
            targeted: OnceCell::new(),
            names_shapes: OnceCell::new(),
        }
    }

    /// Whether some node of the data graph names a shape with `sh:shape`.
    fn names_shapes(&self) -> bool {
        *self.names_shapes.get_or_init(|| {
            let mut pairs = Vec::new();
            self.data.triples(None, Some(sh::SHAPE), None, &mut pairs);
            !pairs.is_empty()
        })
    }

    /// The shapes that may have focus nodes: those with targets, and those a node of the
    /// data graph names with `sh:shape` (SHACL 1.2's explicit shape targets).
    pub fn targeted(&self) -> &[ShapeId] {
        self.targeted.get_or_init(|| {
            let mut out = self.shapes.targeted().to_vec();
            let mut pairs = Vec::new();
            self.data.with_predicate(sh::SHAPE, &mut pairs);
            if pairs.is_empty() {
                return out;
            }
            let known: FxHashSet<ShapeId> = out.iter().copied().collect();
            let mut named: Vec<ShapeId> = pairs
                .iter()
                .filter_map(|(_, shape)| self.shapes.shape(shape))
                .filter(|s| !known.contains(s))
                .collect();
            named.sort_unstable();
            named.dedup();
            out.extend(named);
            out
        })
    }

    /// Runs SHACL-SPARQL queries with evaluators made by `evaluator` (with custom functions).
    pub fn with_evaluator(mut self, evaluator: &'a dyn Evaluator) -> Self {
        self.evaluator = evaluator;
        self
    }

    /// Takes the focus nodes of the shapes' targets from `graph`, a part of the data graph,
    /// instead of the whole data graph (#91), so that the rest (vocabularies, code lists read
    /// by `sh:class` or SPARQL constraints) is read but not validated: class targets are the
    /// instances `graph` types (with the subclasses of the whole data graph),
    /// `sh:targetSubjectsOf` and `sh:targetObjectsOf` its triples, and SPARQL targets the
    /// nodes it has triples about. `sh:targetNode` is kept as given.
    pub fn with_focus_graph(mut self, graph: &'a dyn DataGraph) -> Self {
        self.focus_graph = Some(graph);
        self
    }

    /// For rules: the data graph is the evaluator's data graph and these inferred triples, in
    /// the order they came, so SPARQL targets may run on the evaluator's own store.
    pub(crate) fn with_inferred(mut self, inferred: &'a [oxigraph::model::Triple]) -> Self {
        self.inferred = Some(inferred);
        self
    }

    /// The shapes graph and its IRI, which `$shapesGraph` names in SHACL-SPARQL queries.
    pub fn with_shapes_graph(mut self, name: &'a NamedNode, graph: &'a dyn DataGraph) -> Self {
        self.shapes_graph = Some((name, graph));
        self
    }

    /// The first error since the last call, if any: of a SHACL-SPARQL query, or
    /// [`ShaclError::Cancelled`] when the evaluator said to stop. What was found is then
    /// incomplete.
    pub fn take_error(&self) -> Option<ShaclError> {
        self.halted.set(false);
        self.steps.set(0);
        self.error.borrow_mut().take()
    }

    fn fail(&self, e: ShaclError) {
        let mut error = self.error.borrow_mut();
        if error.is_none() {
            *error = Some(e);
        }
    }

    /// Whether one more result may be kept ([`Evaluator::hold_result`]); if not, the run ends
    /// with an error.
    pub(crate) fn hold_result(&self, result: &ValidationResult<'_>) -> bool {
        if self.halted.get() {
            return false;
        }
        let held = self.evaluator.hold_result(result);
        if let Err(e) = held {
            self.halted.set(true);
            self.fail(ShaclError::Query(e));
            return false;
        }
        true
    }

    pub(crate) fn release_result(&self, result: &ValidationResult<'_>) {
        self.evaluator.release_result(result);
    }

    /// Whether `pattern` matches `text`; a long match stops with the run.
    fn matches(&self, pattern: &spareval::Pattern, text: &str) -> bool {
        let watch = PatternWatch {
            stops: &|| self.evaluator.is_cancelled(),
            refused: RefCell::default(),
        };
        let matches = pattern.is_match(text, Some(&watch));
        if matches.is_none() {
            self.halted.set(true);
            self.fail(watch.refused.take().map_or(ShaclError::Cancelled, |why| {
                ShaclError::Query(format!("sh:pattern is too large: {why}"))
            }));
        }
        matches.unwrap_or(false)
    }

    /// Whether the run is cancelled: asks the evaluator every so many calls, so that it can
    /// be called for each node.
    pub(crate) fn stopped(&self) -> bool {
        if self.halted.get() {
            return true;
        }
        let n = self.steps.get();
        self.steps.set(n.wrapping_add(1));
        if !n.is_multiple_of(ASK_EVERY) || !self.evaluator.is_cancelled() {
            return false;
        }
        self.halted.set(true);
        self.fail(ShaclError::Cancelled);
        true
    }

    /// Counts a check; that of a new focus node forgets what was kept for the one before.
    fn asked(&self, at: At) {
        if at.is_top() && self.nested.replace(0) > self.remember_from {
            self.known.borrow_mut().clear();
        }
    }

    /// Whether to keep the answer of this check of a nested shape: shapes that share nested
    /// shapes, or nodes that share values, otherwise double the work at each level. Only once
    /// a focus node took many checks, as nearly none does, and only for shapes with nested
    /// ones; the answers of listed ones are kept anyway ([`listed`]).
    fn remembers(&self, shape: ShapeId) -> bool {
        let s = self.shapes.get(shape);
        let n = self.nested.get() + 1;
        self.nested.set(n);
        n > self.remember_from
            && !self.shapes.links(shape).listed
            && s.components.iter().any(|c| {
                !nested_shapes(c).is_empty()
                    || matches!(
                        c,
                        Component::MemberShape(_) | Component::ReifierShape { .. }
                    )
            })
    }

    /// Whether to explain property shape `p` of `v`: past many of one focus node, those
    /// explained since are not repeated, as nested property shapes that share others would
    /// otherwise double the same results at each level.
    fn explains(&self, v: &Term, p: ShapeId, detail: bool) -> bool {
        let n = self.explained.get() + 1;
        self.explained.set(n);
        n <= self.remember_from
            || self
                .explained_once
                .borrow_mut()
                .insert((v.clone(), p.0, detail))
    }

    fn runner(&self) -> Runner<'_> {
        Runner {
            data: QueryData {
                data: self.data,
                shapes: self.shapes_graph,
                delta: None,
            },
            evaluator: self.evaluator,
        }
    }

    /// Whether `focus` conforms to `shape`, whatever the shape's targets.
    pub fn conforms_to(&self, focus: &Term, shape: ShapeId) -> bool {
        self.check_any(focus, shape)
    }

    /// Whether `focus` is a target of `shape`.
    pub fn is_target(&self, focus: &Term, shape: ShapeId) -> bool {
        let s = self.shapes.get(shape);
        if self.names_shapes() && self.data.contains(focus, sh::SHAPE, &s.node) {
            return true;
        }
        s.targets.iter().any(|t| match t {
            Target::Node(n) => n == focus,
            Target::Class(c) => self.instance_of(focus, c),
            Target::SubjectsOf(p) => self.data.has_object(focus, p.as_ref()),
            Target::ObjectsOf(p) => self.data.has_subject(p.as_ref(), focus),
            Target::Sparql(i) => self.sparql_targets(*i).contains(focus),
            Target::Where(w) => self.check_any(focus, *w),
        })
    }

    /// The data graph.
    pub(crate) fn data(&self) -> &'a dyn DataGraph {
        self.data
    }

    /// Whether only a few nodes of a large graph are judged from now on: what is read for all
    /// of them is then not worth making.
    pub(crate) fn judge_few(&self, few: bool) {
        self.few.set(few);
    }

    /// Whether [`Validator::focus_nodes`] gives `node` for `shape`: as
    /// [`Validator::is_target`], but a node is only a target of an `sh:targetWhere` that
    /// names no nodes when the data graph has it.
    pub(crate) fn is_focus_node(&self, node: &Term, shape: ShapeId) -> bool {
        if !self.is_target(node, shape) {
            return false;
        }
        let s = self.shapes.get(shape);
        if !s.targets.iter().any(|t| matches!(t, Target::Where(_))) {
            return true;
        }
        let in_graph = || {
            let mut out = Vec::new();
            self.data.outgoing(node, &mut out);
            if !out.is_empty() {
                return true;
            }
            let mut out = Vec::new();
            self.data.triples(None, None, Some(node), &mut out);
            !out.is_empty()
        };
        in_graph()
            || s.targets.iter().any(|t| match t {
                // A shape whose constraints bound its nodes gives them from the graph, or
                // names them itself (`sh:in`, `sh:hasValue`).
                Target::Where(w) => {
                    self.check_any(node, *w)
                        && self.narrow_where(*w, &Graph::new(), &mut Vec::new(), 0)
                }
                Target::Node(n) => n == node,
                _ => false,
            })
    }

    /// The focus nodes of a SPARQL-based target (cached).
    fn sparql_targets(&self, i: u32) -> Rc<FxHashSet<Term>> {
        if let Some(set) = self.targets.borrow().get(&i) {
            return Rc::clone(set);
        }
        let q = &self.shapes.target_queries[i as usize];
        let native = self
            .inferred
            .and_then(|log| self.runner().focus_nodes_native(q, log));
        let found = native.unwrap_or_else(|| {
            self.runner()
                .select(q, Bindings::default())
                .map(|solutions| {
                    solutions
                        .iter()
                        .filter_map(|s| s.get("this").cloned())
                        .collect()
                })
        });
        let set: FxHashSet<Term> = match found {
            Ok(foci) => foci.into_iter().collect(),
            Err(e) => {
                self.fail(e);
                FxHashSet::default()
            }
        };
        let set = Rc::new(set);
        self.targets.borrow_mut().insert(i, Rc::clone(&set));
        set
    }

    /// Runs the SHACL-SPARQL constraints of every shape targeting some of `foci` on those
    /// focus nodes, with one query per constraint (per few thousand nodes), and keeps the
    /// results for [`Validator::conforms`]. Without SHACL-SPARQL it does nothing.
    pub fn prefetch<T: Borrow<Term>>(&self, foci: &[T]) {
        if self.shapes.checks.is_empty() {
            return;
        }
        for &s in self.targeted() {
            let targets: Vec<&Term> = foci
                .iter()
                .map(Borrow::borrow)
                .filter(|f| self.is_target(f, s))
                .collect();
            self.prefetch_for(s, &targets);
        }
    }

    /// Like [`Validator::prefetch`], for checking `foci` against `shape` (whatever its
    /// targets): runs the SHACL-SPARQL constraints of the shape, and of the shapes checked on
    /// the same focus nodes (its property shapes, `sh:node`, `sh:and`, ...).
    pub fn prefetch_for<T: Borrow<Term>>(&self, shape: ShapeId, foci: &[T]) {
        if self.shapes.checks.is_empty() || foci.is_empty() {
            return;
        }
        let mut shapes = vec![shape];
        let mut i = 0;
        while i < shapes.len() {
            let s = self.shapes.get(shapes[i]);
            i += 1;
            let node_shape = s.path.is_none();
            for c in &s.components {
                let next: &[ShapeId] = match c {
                    Component::Property(p) if node_shape => std::slice::from_ref(p),
                    Component::Node(p) | Component::Not(p) if node_shape => std::slice::from_ref(p),
                    Component::And(l) | Component::Or(l) | Component::Xone(l) if node_shape => l,
                    Component::Sparql(k) => {
                        let todo: Vec<&Term> = {
                            let done = self.sparql.borrow();
                            let mut todo: Vec<&Term> = foci
                                .iter()
                                .map(Borrow::borrow)
                                .filter(|f| !done.contains_key(&(*k, (*f).clone())))
                                .collect();
                            todo.dedup();
                            todo
                        };
                        self.run_check(*k, &todo);
                        &[]
                    }
                    _ => &[],
                };
                for n in next {
                    if !shapes.contains(n) {
                        shapes.push(*n);
                    }
                }
            }
        }
    }

    /// The variables the messages a result of `check` reports name (`{$x}`, `{?x}`): the
    /// shape's own `sh:message`, else the check's.
    fn wanted(&self, check: &crate::shapes::SparqlCheck) -> Vec<String> {
        let shape = self.shapes.get(check.shape);
        template_names(if shape.messages.is_empty() {
            &check.messages
        } else {
            &shape.messages
        })
    }

    /// Runs SPARQL check `k` on `foci` and keeps whether each passes.
    fn run_check(&self, k: u32, foci: &[&Term]) {
        if foci.is_empty() {
            return;
        }
        let check = &self.shapes.checks[k as usize];
        let wanted = self.wanted(check);
        let runner = self.runner();
        let mut results: Vec<(Term, bool)> = Vec::with_capacity(foci.len());
        {
            // Checked again (a focus node in two prefetches): its results start over.
            let mut rows = self.sparql_results.borrow_mut();
            for f in foci {
                rows.remove(&(k, (*f).clone()));
            }
        }
        if check.ask {
            // One row per focus and value node; the solutions are the pairs that conform.
            let shape = self.shapes.get(check.shape);
            let mut pairs: Vec<(Term, Term)> = Vec::new();
            for f in foci {
                pairs.extend(
                    self.value_nodes(shape, f)
                        .into_iter()
                        .map(|v| ((*f).clone(), v)),
                );
            }
            let mut passing: FxHashSet<(Term, Term)> = FxHashSet::default();
            let mut failed: FxHashSet<Term> = FxHashSet::default();
            for chunk in pairs.chunks(if check.batch { STORE_BATCH } else { 1 }) {
                let mut b = Bindings::new(vec![var("this"), var("value")]);
                b.rows = chunk
                    .iter()
                    .map(|(f, v)| vec![Some(f.clone()), Some(v.clone())])
                    .collect();
                match runner.select_constraint(&check.query, b, true) {
                    Ok(solutions) => {
                        passing.extend(solutions.iter().filter_map(|s| {
                            Some((s.get("this")?.clone(), s.get("value")?.clone()))
                        }))
                    }
                    Err(e) => {
                        failed.extend(chunk.iter().map(|(f, _)| f.clone()));
                        self.fail(e);
                    }
                }
            }
            let mut ok: FxHashMap<&Term, bool> = foci.iter().map(|f| (*f, true)).collect();
            let mut rows = self.sparql_results.borrow_mut();
            for (f, v) in &pairs {
                if failed.contains(f) || !passing.contains(&(f.clone(), v.clone())) {
                    ok.insert(f, false);
                    let bindings =
                        pick(&wanted, constants(check).chain([("this", f), ("value", v)]));
                    rows.entry((k, f.clone()))
                        .or_default()
                        .push((Some(v.clone()), None, bindings));
                }
            }
            drop(rows);
            results.extend(ok.into_iter().map(|(f, ok)| (f.clone(), ok)));
        } else {
            let mut variables = vec![var("this")];
            if check.bind_value {
                variables.push(var("value"));
            }
            let row = |f: &Term| {
                let mut r = vec![Some(f.clone())];
                if check.bind_value {
                    r.push(Some(f.clone()));
                }
                r
            };
            // More focus nodes than one batch: a whole check runs once, unbound, and keeps
            // the solutions of the focus nodes among them.
            let whole =
                check.whole && check.batch && !check.bind_value && foci.len() > SPARQL_BATCH;
            let size = if whole {
                foci.len()
            } else if check.batch && check.on_store {
                SPARQL_BATCH
            } else if check.batch {
                STORE_BATCH
            } else {
                1
            };
            for chunk in foci.chunks(size) {
                let mut b = Bindings::new(if whole { Vec::new() } else { variables.clone() });
                b.rows = if whole {
                    vec![Vec::new()]
                } else {
                    chunk.iter().map(|f| row(f)).collect()
                };
                let among: FxHashSet<&Term> = if whole {
                    chunk.iter().copied().collect()
                } else {
                    FxHashSet::default()
                };
                // The interval check of `tts:orderedPeriod` from the evaluator itself, when
                // it can (#1032): blank focus nodes can't be named to it.
                // Its focus nodes are looked up a batch at a time even for a whole check: the
                // evaluator reads only their periods.
                let native = check.ordered_period.as_ref().and_then(|path| {
                    if chunk.iter().any(|f| matches!(f, Term::BlankNode(_))) {
                        return None;
                    }
                    let mut all = Vec::new();
                    for part in chunk.chunks(SPARQL_BATCH) {
                        let foci: Vec<Term> = part.iter().map(|f| (*f).clone()).collect();
                        match runner.evaluator.ordered_period(path, &foci)? {
                            Ok(solutions) => all.extend(solutions),
                            Err(e) => return Some(Err(e)),
                        }
                    }
                    Some(Ok(all))
                });
                let solutions = match native {
                    Some(solutions) => solutions.map_err(ShaclError::Query),
                    None if check.on_store => runner.select_on_store(&check.query, b),
                    // Its limit is off the query, but still keeps other rows in another order.
                    None if check.slice.is_some() => {
                        runner.select_batches(&check.query, b, check.batch)
                    }
                    None => runner.select_constraint(&check.query, b, check.batch),
                };
                match solutions {
                    Ok(solutions) => {
                        // Each solution is a result of the focus node it binds `$this` to
                        // (the only one, unbatched), kept for the report.
                        let shape = self.shapes.get(check.shape);
                        let mut violating: FxHashSet<Term> = FxHashSet::default();
                        let mut rows = self.sparql_results.borrow_mut();
                        let mut seen: FxHashMap<&Term, usize> = FxHashMap::default();
                        for s in &solutions {
                            let focus = match s.get("this") {
                                Some(t) if check.batch => t,
                                _ => chunk[0],
                            };
                            if whole && !among.contains(focus) {
                                continue;
                            }
                            if let Some((skip, keep)) = check.slice {
                                let n = seen.entry(focus).or_default();
                                *n += 1;
                                if *n <= skip || keep.is_some_and(|keep| *n - skip > keep) {
                                    continue;
                                }
                            }
                            let value = s
                                .get("value")
                                .cloned()
                                .or_else(|| shape.path.is_none().then(|| focus.clone()));
                            let path = match s.get("path") {
                                Some(Term::NamedNode(p)) => Some(Path::Predicate(p.clone())),
                                _ => None,
                            };
                            violating.insert(focus.clone());
                            let bindings = pick(
                                &wanted,
                                constants(check).chain(s.iter().map(|(v, t)| (v.as_str(), t))),
                            );
                            rows.entry((k, focus.clone()))
                                .or_default()
                                .push((value, path, bindings));
                        }
                        results.extend(
                            chunk
                                .iter()
                                .map(|f| ((*f).clone(), !violating.contains(*f))),
                        );
                    }
                    Err(e) => {
                        results.extend(chunk.iter().map(|f| ((*f).clone(), false)));
                        self.fail(e);
                    }
                }
            }
        }
        let mut cache = self.sparql.borrow_mut();
        for (f, ok) in results {
            cache.insert((k, f), ok);
        }
    }

    /// The results of SPARQL check `k` for `focus`, which fails it: `(sh:value, sh:resultPath)`
    /// per solution of a SELECT check (`?value`, or the focus node of a node shape; `?path`
    /// if it is an IRI, or else the shape's path), per failing value node of an ASK validator.
    /// They come from the query that checked the focus node; a focus node that failed
    /// without any (a query error) gets one result. Solutions that would give the same result
    /// (the same value, path and message bindings) give it once (#91), as pySHACL does: a query
    /// that joins through several paths returns a row per path.
    fn sparql_results(&self, k: u32, focus: &Term) -> Vec<SparqlRow> {
        if !self.sparql.borrow().contains_key(&(k, focus.clone())) {
            self.run_check(k, &[focus]);
        }
        match self.sparql_results.borrow().get(&(k, focus.clone())) {
            Some(rows) if !rows.is_empty() => {
                let mut seen = FxHashSet::default();
                rows.iter().filter(|r| seen.insert(*r)).cloned().collect()
            }
            _ => {
                let check = &self.shapes.checks[k as usize];
                let shape = self.shapes.get(check.shape);
                let bindings = pick(
                    &self.wanted(check),
                    constants(check).chain([("this", focus)]),
                );
                vec![(shape.path.is_none().then(|| focus.clone()), None, bindings)]
            }
        }
    }

    /// Whether `focus` passes SPARQL check `k`.
    fn sparql_check(&self, k: u32, focus: &Term) -> bool {
        let key = (k, focus.clone());
        if let Some(&ok) = self.sparql.borrow().get(&key) {
            return ok;
        }
        self.run_check(k, &[focus]);
        self.sparql.borrow().get(&key).copied().unwrap_or(false)
    }

    /// Whether `focus` conforms to every shape that targets it.
    pub fn conforms(&self, focus: &Term) -> bool {
        self.targeted()
            .iter()
            .all(|&s| !self.is_target(focus, s) || self.check_any(focus, s))
    }

    /// The focus nodes of a shape's targets in the data graph.
    pub fn focus_nodes(&self, shape: ShapeId) -> Vec<Term> {
        self.nodes_of_targets(shape, self.focus_graph)
    }

    /// The nodes of a shape's targets in `focus_graph`, or in the data graph when `None`.
    fn nodes_of_targets(&self, shape: ShapeId, focus_graph: Option<&dyn DataGraph>) -> Vec<Term> {
        let mut out = Vec::new();
        let g = focus_graph.unwrap_or(self.data);
        // Explicit shape targets (SHACL 1.2): the nodes that name the shape with `sh:shape`.
        g.subjects(sh::SHAPE, &self.shapes.get(shape).node, &mut out);
        for t in &self.shapes.get(shape).targets {
            match t {
                Target::Node(n) => out.push(n.clone()),
                Target::Class(c) => {
                    for class in self.subclasses(c) {
                        g.subjects(rdf::TYPE, &class, &mut out);
                    }
                }
                Target::SubjectsOf(p) => {
                    let mut pairs = Vec::new();
                    g.with_predicate(p.as_ref(), &mut pairs);
                    out.extend(pairs.into_iter().map(|(s, _)| s));
                }
                Target::ObjectsOf(p) => {
                    let mut pairs = Vec::new();
                    g.with_predicate(p.as_ref(), &mut pairs);
                    out.extend(pairs.into_iter().map(|(_, o)| o));
                }
                Target::Where(w) => {
                    let mut nodes = Vec::new();
                    self.where_candidates(*w, g, &mut nodes);
                    dedup(&mut nodes);
                    out.extend(nodes.into_iter().filter(|n| self.check_any(n, *w)));
                }
                Target::Sparql(i) => {
                    let found = self.sparql_targets(*i);
                    match focus_graph {
                        None => out.extend(found.iter().cloned()),
                        Some(g) => {
                            let mut about = Vec::new();
                            out.extend(
                                found
                                    .iter()
                                    .filter(|n| {
                                        about.clear();
                                        g.outgoing(n, &mut about);
                                        !about.is_empty()
                                    })
                                    .cloned(),
                            );
                        }
                    }
                }
            }
        }
        dedup(&mut out);
        out
    }

    /// The properties `sh:closed sh:ByTypes` allows `v` through its types (`rdf:type` in the
    /// data graph): those [`by_types`] gives each. Empty for a shape closed with `true`.
    fn allowed_by_types(
        &self,
        v: &Term,
        by_types: Option<&FxHashMap<Term, FxHashSet<NamedNode>>>,
    ) -> FxHashSet<NamedNode> {
        let mut out = FxHashSet::default();
        if let Some(by_types) = by_types {
            let mut types = Vec::new();
            self.data.objects(v, rdf::TYPE, &mut types);
            for t in &types {
                if let Some(props) = by_types.get(t) {
                    out.extend(props.iter().cloned());
                }
            }
        }
        out
    }

    /// The nodes of `g` that may conform to shape `w` of an `sh:targetWhere`: those
    /// [`Validator::narrow_where`] gives, else every subject and object of `g`, read one
    /// predicate at a time into a set (the distinct nodes, not every triple, are held).
    pub(crate) fn where_candidates(&self, w: ShapeId, g: &dyn DataGraph, out: &mut Vec<Term>) {
        if self.narrow_where(w, g, out, 0) {
            return;
        }
        let mut predicates = Vec::new();
        g.predicates(&mut predicates);
        predicates.sort_unstable();
        predicates.dedup();
        let mut nodes: FxHashSet<Term> = FxHashSet::default();
        let mut pairs = Vec::new();
        for p in &predicates {
            pairs.clear();
            g.with_predicate(p.as_ref(), &mut pairs);
            for (s, o) in pairs.drain(..) {
                nodes.insert(s);
                nodes.insert(o);
            }
        }
        out.extend(nodes);
    }

    /// Appends to `out` a superset of the nodes of `g` that conform to shape `w`, and returns
    /// `true`, when a constraint of `w` bounds them: for a node shape its `sh:hasValue`,
    /// `sh:in` or `sh:class`, or any bounded shape of its `sh:node`, `sh:and` or `sh:property`;
    /// for a property shape whose path is a predicate or its inverse, `sh:minCount` of 1 or
    /// more or `sh:hasValue` (the subjects, or objects, of that predicate). Returns `false`
    /// (and appends nothing) otherwise.
    pub(crate) fn narrow_where(
        &self,
        w: ShapeId,
        g: &dyn DataGraph,
        out: &mut Vec<Term>,
        depth: usize,
    ) -> bool {
        let s = self.shapes.get(w);
        if s.deactivated || depth > 16 {
            return false;
        }
        if let Some(path) = &s.path {
            let (p, inverse) = match path {
                Path::Predicate(p) => (p, false),
                Path::Inverse(inner) => match inner.as_ref() {
                    Path::Predicate(p) => (p, true),
                    _ => return false,
                },
                _ => return false,
            };
            let required = s.components.iter().any(|c| match c {
                Component::MinCount(n) => *n >= 1,
                Component::HasValue(_) => true,
                _ => false,
            });
            if !required {
                return false;
            }
            let mut pairs = Vec::new();
            g.with_predicate(p.as_ref(), &mut pairs);
            out.extend(pairs.into_iter().map(|(s, o)| if inverse { o } else { s }));
            return true;
        }
        for c in &s.components {
            match c {
                Component::HasValue(v) => {
                    out.push(v.clone());
                    return true;
                }
                Component::In(values) => {
                    out.extend(values.iter().cloned());
                    return true;
                }
                Component::Class(classes) => {
                    for c in classes {
                        for class in self.subclasses(c) {
                            g.subjects(rdf::TYPE, &class, out);
                        }
                    }
                    return true;
                }
                _ => {}
            }
        }
        // A node conforms to each of these, so any bounded one bounds the shape.
        for c in &s.components {
            let members: &[ShapeId] = match c {
                Component::Node(m) | Component::Property(m) => std::slice::from_ref(m),
                Component::And(ms) => ms,
                _ => continue,
            };
            for &m in members {
                if self.narrow_where(m, g, out, depth + 1) {
                    return true;
                }
            }
        }
        false
    }

    /// Validates the whole data graph: every focus node of every targeted shape. Returns the
    /// `(focus node, shape)` pairs that do not conform; empty when the graph conforms.
    pub fn validate(&self) -> Vec<(Term, ShapeId)> {
        let mut out = Vec::new();
        for &s in self.targeted() {
            if let Some((ids, foci)) = self.focus_ids(s) {
                self.prefetch_ids(ids, s, &foci);
                out.extend(
                    foci.into_iter()
                        .filter(|&f| !self.check_id(ids, f, s, At::TOP))
                        .filter_map(|f| Some((ids.term_of(f)?, s))),
                );
                continue;
            }
            let foci = self.focus_nodes(s);
            self.prefetch_for(s, &foci);
            for focus in foci {
                if !self.check_any(&focus, s) {
                    out.push((focus, s));
                }
            }
        }
        out
    }

    /// Validates the whole data graph as [`Validator::validate`] does, and gives why each
    /// focus node fails: one [`ValidationResult`] per failing constraint (per failing value
    /// node, for constraints on each value), as they are found. Results of property shapes
    /// name the property shape as `sh:sourceShape`; failures of shapes reached through
    /// `sh:node`, `sh:not`, `sh:and`, `sh:or`, `sh:xone` or `sh:qualifiedValueShape` are one
    /// result of that constraint, whose [`ValidationResult::details`] (`sh:detail`) are the
    /// results of the value node against the nested shapes it fails: the shape of `sh:node`,
    /// the members of `sh:and`, `sh:or` and `sh:xone`, and for `sh:qualifiedMinCount` the
    /// qualified shape (`sh:not` has none, its shape conforms). At most about 1,000 details
    /// (`MAX_DETAILS`) per focus node and targeted shape.
    ///
    /// The time each targeted shape takes is kept for [`Validator::shape_counts`]: from
    /// finding its focus nodes to checking the last one, with the shapes it reaches, but not
    /// the time `emit` takes.
    pub fn report(&self, emit: &mut dyn FnMut(ValidationResult<'a>)) {
        for &s in self.targeted() {
            let start = Instant::now();
            let mut emitting = Duration::ZERO;
            self.report_shape(s, &mut |r| {
                let t = Instant::now();
                emit(r);
                emitting += t.elapsed();
            });
            if self.halted.get() {
                return;
            }
            let took = start.elapsed().saturating_sub(emitting);
            *self.times.borrow_mut().entry(s.0).or_default() += took;
        }
    }

    /// [`Validator::report`] for the focus nodes of one targeted shape.
    fn report_shape(&self, s: ShapeId, emit: &mut dyn FnMut(ValidationResult<'a>)) {
        if let Some((ids, foci)) = self.focus_ids(s) {
            self.focused.borrow_mut().insert(s.0, foci.len());
            self.prefetch_ids(ids, s, &foci);
            for f in foci {
                if self.stopped() {
                    return;
                }
                if !self.check_id(ids, f, s, At::TOP)
                    && let Some(focus) = ids.term_of(f)
                {
                    self.explain_focus(&focus, s, emit);
                }
            }
            return;
        }
        let foci = self.focus_nodes(s);
        self.focused.borrow_mut().insert(s.0, foci.len());
        self.prefetch_for(s, &foci);
        for focus in foci {
            if self.stopped() {
                return;
            }
            if !self.check_any(&focus, s) {
                self.explain_focus(&focus, s, emit);
            }
        }
    }

    /// What [`Validator::report`] checked: unlike [`Validator::shape_counts`], known from the
    /// run itself, without another walk over the data.
    pub fn checked(&self) -> Checked {
        let focused = self.focused.borrow();
        Checked {
            shapes: self.shapes.len(),
            targeted: self
                .targeted()
                .iter()
                .map(|s| (s.0, self.shapes.get(*s)))
                .filter(|(_, shape)| !shape.deactivated)
                .map(|(id, shape)| {
                    let foci = focused.get(&id).copied().unwrap_or(0);
                    (shape.iri.clone(), foci)
                })
                .collect(),
        }
    }

    /// Why `focus` fails `shape`, as [`Validator::report`] gives it, whatever the shape's
    /// targets; nothing when it conforms.
    pub fn report_focus(
        &self,
        focus: &Term,
        shape: ShapeId,
        emit: &mut dyn FnMut(ValidationResult<'a>),
    ) {
        if !self.check_any(focus, shape) {
            self.explain_focus(focus, shape, emit);
        }
    }

    /// Why each of `foci` fails `shape`, as [`Validator::report_focus`] gives it, in their
    /// order, after running the SHACL-SPARQL constraints once for all of them
    /// ([`Validator::prefetch_for`]). For a report on a list of nodes, such as the edges of
    /// a route (#951); a conform-only check stays [`Validator::conforms_to`].
    pub fn report_foci<T: Borrow<Term>>(
        &self,
        foci: &[T],
        shape: ShapeId,
        emit: &mut dyn FnMut(ValidationResult<'a>),
    ) {
        self.prefetch_for(shape, foci);
        for focus in foci {
            self.report_focus(focus.borrow(), shape, emit);
        }
    }

    /// How many nodes each shape was checked against in [`Validator::report`], for every shape
    /// reached (including those that conform) and every targeted shape (with 0 focus nodes
    /// if its targets are empty), in the order of the shapes graph: a targeted
    /// shape is checked against its focus nodes; a shape reached through `sh:property`,
    /// `sh:node`, `sh:not`, `sh:and`, `sh:or`, `sh:xone` or `sh:qualifiedValueShape` against
    /// the value nodes of its parent, once per parent focus node (so a node reached from two
    /// parents counts twice), and the distinct focus nodes of each shape (each once). The
    /// value nodes of a property shape are those of its path; a node shape's value node is
    /// its focus node. The failing focus nodes are 0: see [`crate::FailingFocusNodes`]. A
    /// targeted shape also has the time [`Validator::report`] took on it.
    pub fn shape_counts(&self) -> Vec<ShapeCount> {
        let mut counts = vec![(0usize, 0usize); self.shapes.len()];
        let mut distinct: Vec<FxHashSet<u64>> = vec![FxHashSet::default(); self.shapes.len()];
        for &s in self.targeted() {
            for focus in self.focus_nodes(s) {
                self.count(focus, s, &mut counts, &mut distinct);
            }
        }
        let shapes = self.shapes;
        let targeted: FxHashSet<u32> = shapes.targeted().iter().map(|s| s.0).collect();
        let times = self.times.borrow();
        counts
            .into_iter()
            .enumerate()
            .filter(|(i, (f, _))| *f > 0 || targeted.contains(&(*i as u32)))
            .map(|(i, (focus_nodes, value_nodes))| {
                let s = shapes.get(ShapeId(i as u32));
                ShapeCount {
                    shape: s.node.clone(),
                    iri: s.iri.clone(),
                    property: s.path.is_some(),
                    focus_nodes,
                    value_nodes,
                    distinct_focus_nodes: distinct[i].len(),
                    failing_focus_nodes: 0,
                    validation_time: times.get(&(i as u32)).copied(),
                }
            })
            .collect()
    }

    /// Adds to `counts` what a check of `focus` against `shape` reaches, one level of nested
    /// shapes at a time: a node reached many times at one level is walked from once.
    fn count(
        &self,
        focus: Term,
        shape: ShapeId,
        counts: &mut [(usize, usize)],
        distinct: &mut [FxHashSet<u64>],
    ) {
        // Fewer are not worth looking for repeats.
        const MERGE_FROM: usize = 1024;
        let mut level = vec![(focus, shape, 1usize)];
        for _ in 0..=MAX_DEPTH {
            let mut next: Vec<(Term, ShapeId, usize)> = Vec::new();
            let mut merge_at = MERGE_FROM;
            for (focus, shape, times) in level {
                let s = self.shapes.get(shape);
                if s.deactivated {
                    continue;
                }
                if self.stopped() {
                    return;
                }
                let values = self.value_nodes(s, &focus);
                let c = &mut counts[shape.0 as usize];
                c.0 = c.0.saturating_add(times);
                c.1 = c.1.saturating_add(times.saturating_mul(values.len()));
                distinct[shape.0 as usize].insert(term_hash(&focus));
                for &n in s.components.iter().flat_map(nested_shapes) {
                    next.extend(values.iter().map(|v| (v.clone(), n, times)));
                }
                if next.len() > merge_at {
                    merge(&mut next);
                    merge_at = MERGE_FROM.max(2 * next.len());
                }
            }
            if next.is_empty() {
                return;
            }
            level = next;
        }
    }

    /// The results of `focus` against `shape`, which it fails.
    fn explain_focus(
        &self,
        focus: &Term,
        shape: ShapeId,
        emit: &mut dyn FnMut(ValidationResult<'a>),
    ) {
        if self.explained.replace(0) > self.remember_from {
            self.explained_once.borrow_mut().clear();
        }
        // Property shapes of property shapes are explained as they come, and those that are
        // too deep for the stack after the others.
        let mut why = Explaining {
            depth: 0,
            budget: Rc::new(Cell::new(MAX_DETAILS)),
            active: FxHashSet::default(),
            left: Some(Vec::new()),
        };
        let mut seen = FxHashSet::default();
        let mut next = vec![(focus.clone(), shape)];
        while let Some((focus, shape)) = next.pop() {
            self.explain(&focus, shape, &mut why, emit);
            let left = why.left.as_mut().map(std::mem::take).unwrap_or_default();
            next.extend(left.into_iter().rev().filter(|l| seen.insert(l.clone())));
        }
    }

    /// The results of `focus` against `shape`, which it fails.
    fn explain(
        &self,
        focus: &Term,
        shape: ShapeId,
        why: &mut Explaining,
        emit: &mut dyn FnMut(ValidationResult<'a>),
    ) {
        let shapes: &'a Shapes = self.shapes;
        let s: &'a Shape = shapes.get(shape);
        if s.deactivated {
            return;
        }
        if why.depth > MAX_DEPTH {
            if let Some(left) = &mut why.left {
                left.push((focus.clone(), shape));
            }
            return;
        }
        // Its results are being given already, further up.
        let this = (focus.clone(), shape);
        if !why.active.insert(this.clone()) {
            return;
        }
        why.depth += 1;
        self.explain_constraints(focus, shape, s, why, emit);
        why.depth -= 1;
        why.active.remove(&this);
    }

    fn explain_constraints(
        &self,
        focus: &Term,
        shape: ShapeId,
        s: &'a Shape,
        why: &mut Explaining,
        emit: &mut dyn FnMut(ValidationResult<'a>),
    ) {
        let shapes: &'a Shapes = self.shapes;
        let at = At::shape(shape);
        let values = self.value_nodes(s, focus);
        for (i, c) in s.components.iter().enumerate() {
            if self.stopped() {
                return;
            }
            // A severity on the constraint's own triple, else the shape's.
            let severity: &'a Term = s
                .severities
                .get(i)
                .and_then(Option::as_ref)
                .unwrap_or(&s.severity);
            let result =
                |value: Option<Term>, component: Term, messages: &'a [Term]| ValidationResult {
                    focus_node: focus.clone(),
                    result_path: s.path.as_ref().map(Cow::Borrowed),
                    value,
                    source_shape: &s.node,
                    source_shape_iri: &s.iri,
                    source_constraint_component: component,
                    source_constraint: None,
                    severity,
                    messages: Cow::Borrowed(if s.messages.is_empty() {
                        messages
                    } else {
                        &s.messages
                    }),
                    details: Vec::new(),
                };
            if let Component::Property(p) = c {
                for v in &values {
                    if !self.check(v, *p, at) && self.explains(v, *p, why.left.is_none()) {
                        self.explain(v, *p, why, emit);
                    }
                }
                continue;
            }
            // A check that was cancelled fails: that is no result.
            if self.component(c, focus, &values, at) || self.halted.get() {
                continue;
            }
            // Components whose results name other value nodes than "each value that fails".
            match c {
                Component::HasValue(_) => {
                    emit(result(None, core_component("HasValue"), &[]));
                    continue;
                }
                Component::UniqueLang => {
                    // One result per language tag used more than once.
                    let mut seen: FxHashMap<(String, Option<BaseDirection>), usize> =
                        FxHashMap::default();
                    for v in &values {
                        if let Term::Literal(l) = v
                            && let Some(key) = lang_key(l)
                        {
                            *seen.entry(key).or_default() += 1;
                        }
                    }
                    for _ in seen.values().filter(|&&n| n > 1) {
                        emit(result(None, core_component("UniqueLang"), &[]));
                    }
                    continue;
                }
                Component::Equals(p) => {
                    // Each value node that is not a value of `p`, and each value of `p`
                    // that is not a value node.
                    let others = self.objects(focus, p);
                    let component = core_component("Equals");
                    for v in values.iter().filter(|v| !others.contains(v)) {
                        emit(result(Some(v.clone()), component.clone(), &[]));
                    }
                    for o in others.iter().filter(|o| !values.contains(o)) {
                        emit(result(Some(o.clone()), component.clone(), &[]));
                    }
                    continue;
                }
                Component::LessThan(p) | Component::LessThanOrEquals(p) => {
                    // One result per value node and value of `p` that are not in order.
                    let strict = matches!(c, Component::LessThan(_));
                    let component = core_component(if strict {
                        "LessThan"
                    } else {
                        "LessThanOrEquals"
                    });
                    let others = self.objects(focus, p);
                    for v in &values {
                        for o in &others {
                            let ok = match compare(v, o) {
                                Some(Ordering::Less) => true,
                                Some(Ordering::Equal) => !strict,
                                _ => false,
                            };
                            if !ok {
                                emit(result(Some(v.clone()), component.clone(), &[]));
                            }
                        }
                    }
                    continue;
                }
                Component::Closed { allowed, by_types } => {
                    // One result per statement of a property that is not allowed, with the
                    // property as path and its object as value.
                    let component = core_component("Closed");
                    for v in &values {
                        let typed = self.allowed_by_types(v, by_types.as_deref());
                        let mut out = Vec::new();
                        self.data.outgoing(v, &mut out);
                        for (p, o) in out
                            .into_iter()
                            .filter(|(p, _)| !allowed.contains(p) && !typed.contains(p))
                        {
                            emit(ValidationResult {
                                focus_node: focus.clone(),
                                result_path: Some(Cow::Owned(Path::Predicate(p))),
                                value: Some(o),
                                source_shape: &s.node,
                                source_shape_iri: &s.iri,
                                source_constraint_component: component.clone(),
                                source_constraint: None,
                                severity,
                                messages: Cow::Borrowed(&s.messages),
                                details: Vec::new(),
                            });
                        }
                    }
                    continue;
                }
                _ => {}
            }
            let (local, per_value) = match c {
                Component::MinCount(_) => ("MinCount", false),
                Component::MaxCount(_) => ("MaxCount", false),
                Component::HasValue(_) => ("HasValue", false),
                Component::UniqueLang => ("UniqueLang", false),
                Component::Equals(_) => ("Equals", false),
                Component::Qualified {
                    shape,
                    min,
                    max,
                    siblings,
                    ..
                } => {
                    let value = s.path.is_none().then(|| focus.clone());
                    let count = self.qualified_count(*shape, siblings, &values, at);
                    if min.is_some_and(|m| count < m) {
                        // Too few conform: why the others do not.
                        let mut r = result(value.clone(), core_component("QualifiedMinCount"), &[]);
                        for v in &values {
                            if why.budget.get() > 0 && !self.check(v, *shape, at) {
                                self.details(v, *shape, why, &mut r.details);
                            }
                        }
                        emit(r);
                    }
                    // Both fail when the minimum is above the maximum.
                    let count = self.qualified_count(*shape, siblings, &values, at.negated());
                    if max.is_some_and(|m| count > m) {
                        emit(result(value, core_component("QualifiedMaxCount"), &[]));
                    }
                    continue;
                }
                Component::In(_) => ("In", true),
                Component::NodeKind(_) => ("NodeKind", true),
                Component::Datatype(_) => ("Datatype", true),
                Component::MinExclusive(_) => ("MinExclusive", true),
                Component::MinInclusive(_) => ("MinInclusive", true),
                Component::MaxExclusive(_) => ("MaxExclusive", true),
                Component::MaxInclusive(_) => ("MaxInclusive", true),
                Component::MinLength(_) => ("MinLength", true),
                Component::MaxLength(_) => ("MaxLength", true),
                Component::Pattern(_) => ("Pattern", true),
                Component::LanguageIn(_) => ("LanguageIn", true),
                Component::Class(_) => ("Class", true),
                Component::Disjoint(_) => ("Disjoint", true),
                Component::SubsetOf(_) => ("SubsetOf", true),
                Component::LessThan(_) => ("LessThan", true),
                Component::LessThanOrEquals(_) => ("LessThanOrEquals", true),
                Component::Closed { .. } => ("Closed", true),
                Component::Not(_) => ("Not", true),
                Component::And(_) => ("And", true),
                Component::Or(_) => ("Or", true),
                Component::Xone(_) => ("Xone", true),
                Component::Node(_) => ("Node", true),
                Component::MemberShape(_) => ("MemberShape", true),
                Component::MinListLength(_) => ("MinListLength", true),
                Component::MaxListLength(_) => ("MaxListLength", true),
                Component::UniqueMembers => ("UniqueMembers", true),
                Component::RootClass(_) => ("RootClass", true),
                Component::SingleLine => ("SingleLine", true),
                Component::SomeValue(_) => ("SomeValue", false),
                Component::ReifierShape {
                    shape,
                    required,
                    path,
                } => {
                    // One result per reifier that does not conform, and one per value node
                    // without a reifier when one is required; each with the value node.
                    let component = core_component("ReifierShape");
                    for v in &values {
                        let Some(rs) = self.reifiers(path, focus, v) else {
                            continue;
                        };
                        if rs.is_empty() && *required {
                            emit(result(Some(v.clone()), component.clone(), &[]));
                        }
                        for r in rs {
                            if !self.check(&r, *shape, at) {
                                let mut res = result(Some(v.clone()), component.clone(), &[]);
                                if why.budget.get() > 0 {
                                    self.details(&r, *shape, why, &mut res.details);
                                }
                                emit(res);
                            }
                        }
                    }
                    continue;
                }
                Component::UniqueValuesFor { .. } => {
                    // One result per value node; on a node shape it is the focus node itself,
                    // and the result has no `sh:value`.
                    let component = core_component("UniqueValuesFor");
                    for v in &values {
                        if !self.component(c, focus, std::slice::from_ref(v), at) {
                            let value = s.path.is_some().then(|| v.clone());
                            emit(result(value, component.clone(), &[]));
                        }
                    }
                    continue;
                }
                Component::Property(_) => unreachable!("handled above"),
                Component::Sparql(k) => {
                    let check = &shapes.checks[*k as usize];
                    for (value, path, bindings) in self.sparql_results(*k, focus) {
                        let mut r = result(value, check.source.clone(), &check.messages);
                        if let Cow::Borrowed(messages) = r.messages {
                            r.messages = fill_messages(messages, &bindings);
                        }
                        if let Some(path) = path {
                            r.result_path = Some(Cow::Owned(path));
                        }
                        r.source_constraint = check.constraint.clone();
                        emit(r);
                    }
                    continue;
                }
            };
            let component = core_component(local);
            if per_value {
                for v in &values {
                    if !self.component(c, focus, std::slice::from_ref(v), at) {
                        let mut r = result(Some(v.clone()), component.clone(), &[]);
                        let nested: &[ShapeId] = match c {
                            Component::Node(n) => std::slice::from_ref(n),
                            Component::And(l) | Component::Or(l) | Component::Xone(l) => l,
                            _ => &[],
                        };
                        for &n in nested {
                            if why.budget.get() > 0 && !self.check(v, n, at) {
                                self.details(v, n, why, &mut r.details);
                            }
                        }
                        emit(r);
                    }
                }
            } else {
                let value = s.path.is_none().then(|| focus.clone());
                emit(result(value, component, &[]));
            }
        }
    }

    /// Adds to `out` the results of `value` against `shape`, which it fails, as long as the
    /// budget lasts.
    fn details(
        &self,
        value: &Term,
        shape: ShapeId,
        why: &mut Explaining,
        out: &mut Vec<ValidationResult<'a>>,
    ) {
        if why.budget.get() == 0 {
            return;
        }
        // A result is kept even when its own details used up the budget, so that every level
        // says what failed; only details not yet looked for are left out.
        let left = why.left.take();
        let budget = Rc::clone(&why.budget);
        self.explain(value, shape, why, &mut |r| {
            budget.set(budget.get().saturating_sub(1));
            out.push(r);
        });
        why.left = left;
    }

    /// The reifiers of the triple `path` makes from `focus` to `value` (`?r rdf:reifies
    /// <<( focus p value )>>`, or `<<( value p focus )>>` for an inverse path); `None` when
    /// the path is not one predicate, or a subject would be a literal or a triple term.
    fn reifiers(&self, path: &Path, focus: &Term, value: &Term) -> Option<Vec<Term>> {
        let (s, p, o) = match path {
            Path::Predicate(p) => (focus, p, value),
            Path::Inverse(inner) => match inner.as_ref() {
                Path::Predicate(p) => (value, p, focus),
                _ => return None,
            },
            _ => return None,
        };
        let subject = match s {
            Term::NamedNode(n) => NamedOrBlankNode::from(n.clone()),
            Term::BlankNode(b) => NamedOrBlankNode::from(b.clone()),
            _ => return None,
        };
        let triple: Term = Triple::new(subject, p.clone(), o.clone()).into();
        let mut out = Vec::new();
        self.data.subjects(rdf::REIFIES, &triple, &mut out);
        dedup(&mut out);
        Some(out)
    }

    /// Whether no other target node of `shape` than `v` has exactly the values of `v` for
    /// `properties` (`sh:uniqueValuesFor`). A node without any of the values is unique.
    fn unique_values(&self, shape: ShapeId, properties: &[NamedNode], v: &Term) -> bool {
        let Some(key) = self.unique_key(properties, v) else {
            return true;
        };
        if self.few.get() {
            return !self.shares_key(shape, properties, v, &key);
        }
        let counts = self.unique_counts(shape, properties);
        let mine = usize::from(self.target_nodes(shape).contains(v));
        counts.get(&key).copied().unwrap_or(0) <= mine
    }

    /// Whether another target node of `shape` than `v` has the values `key` of `v`: looked up
    /// from the value the fewest nodes have.
    fn shares_key(
        &self,
        shape: ShapeId,
        properties: &[NamedNode],
        v: &Term,
        key: &UniqueKey,
    ) -> bool {
        /// So few nodes that no other value is looked up to find fewer.
        const FEW: usize = 64;
        let mut fewest: Option<Vec<Term>> = None;
        for (p, values) in properties.iter().zip(key) {
            let Some(value) = values.first() else {
                continue;
            };
            let mut nodes = Vec::new();
            self.data.subjects(p.as_ref(), value, &mut nodes);
            if fewest.as_ref().is_none_or(|f| nodes.len() < f.len()) {
                fewest = Some(nodes);
            }
            if fewest.as_ref().is_some_and(|f| f.len() <= FEW) {
                break;
            }
        }
        fewest.unwrap_or_default().iter().any(|n| {
            n != v
                && self.unique_key(properties, n).as_ref() == Some(key)
                && self.is_focus_node(n, shape)
        })
    }

    /// The sorted values of each of `properties` of `node`; `None` when it has none at all.
    fn unique_key(&self, properties: &[NamedNode], node: &Term) -> Option<UniqueKey> {
        let mut any = false;
        let key = properties
            .iter()
            .map(|p| {
                let mut out = Vec::new();
                self.data.objects(node, p.as_ref(), &mut out);
                dedup(&mut out);
                out.sort_by_cached_key(Term::to_string);
                any |= !out.is_empty();
                out
            })
            .collect();
        any.then_some(key)
    }

    fn unique_counts(
        &self,
        shape: ShapeId,
        properties: &[NamedNode],
    ) -> Rc<FxHashMap<UniqueKey, usize>> {
        let k = (shape.0, properties.to_vec());
        if let Some(counts) = self.unique_keys.borrow().get(&k) {
            return Rc::clone(counts);
        }
        let mut counts = FxHashMap::default();
        for node in self.target_nodes(shape).iter() {
            if self.stopped() {
                return Rc::default();
            }
            if let Some(key) = self.unique_key(properties, node) {
                *counts.entry(key).or_insert(0) += 1;
            }
        }
        let counts = Rc::new(counts);
        self.unique_keys.borrow_mut().insert(k, Rc::clone(&counts));
        counts
    }

    /// The target nodes of `shape` in the whole data graph, also when validating the focus
    /// nodes of a part of it.
    fn target_nodes(&self, shape: ShapeId) -> Rc<FxHashSet<Term>> {
        if let Some(t) = self.all_targets.borrow().get(&shape.0) {
            return Rc::clone(t);
        }
        let t: Rc<FxHashSet<Term>> =
            Rc::new(self.nodes_of_targets(shape, None).into_iter().collect());
        if !self.halted.get() {
            self.all_targets.borrow_mut().insert(shape.0, Rc::clone(&t));
        }
        t
    }

    /// `c` and its subclasses, transitively.
    fn subclasses(&self, c: &Term) -> Vec<Term> {
        let mut out = vec![c.clone()];
        let mut seen: FxHashSet<Term> = out.iter().cloned().collect();
        let mut i = 0;
        let mut next = Vec::new();
        while i < out.len() {
            next.clear();
            self.data.subjects(rdfs::SUB_CLASS_OF, &out[i], &mut next);
            for n in next.drain(..) {
                if seen.insert(n.clone()) {
                    out.push(n);
                }
            }
            i += 1;
        }
        out
    }

    /// Whether `node` is a SHACL instance of `class` (`rdf:type/rdfs:subClassOf*`).
    fn instance_of(&self, node: &Term, class: &Term) -> bool {
        if matches!(node, Term::Literal(_)) {
            return false;
        }
        let mut types = Vec::new();
        self.data.objects(node, rdf::TYPE, &mut types);
        types
            .iter()
            .any(|t| t == class || self.is_subclass(t, class))
    }

    fn is_subclass(&self, t: &Term, class: &Term) -> bool {
        let key = (t.clone(), class.clone());
        if let Some(&known) = self.subclass.borrow().get(&key) {
            return known;
        }
        let mut seen: FxHashSet<Term> = FxHashSet::default();
        let mut frontier = vec![t.clone()];
        let mut found = false;
        let mut next = Vec::new();
        'search: while !frontier.is_empty() {
            next.clear();
            for n in &frontier {
                self.data.objects(n, rdfs::SUB_CLASS_OF, &mut next);
            }
            frontier.clear();
            for n in next.drain(..) {
                if &n == class {
                    found = true;
                    break 'search;
                }
                if seen.insert(n.clone()) {
                    frontier.push(n);
                }
            }
        }
        self.subclass.borrow_mut().insert(key, found);
        found
    }

    /// The value nodes of `focus` for `s`: the focus itself for a node shape; for a property
    /// shape the nodes its path reaches, then its `sh:values`, or its `sh:defaultValue` when
    /// there are none (SHACL 1.2 Core, value nodes of property shapes).
    pub(super) fn value_nodes(&self, s: &Shape, focus: &Term) -> Vec<Term> {
        let Some(p) = &s.path else {
            return vec![focus.clone()];
        };
        let mut values = self.objects(focus, p);
        for v in &s.values {
            if !values.contains(v) {
                values.push(v.clone());
            }
        }
        if values.is_empty()
            && let Some(d) = &s.default_value
        {
            values.push(d.clone());
        }
        values
    }

    fn check(&self, focus: &Term, shape: ShapeId, at: At) -> bool {
        if self.shapes.get(shape).deactivated {
            return true;
        }
        self.asked(at);
        if self.shapes.links(shape).listed {
            return self.check_listed(focus, shape, at);
        }
        self.holds(focus, shape, at)
    }

    /// Whether the constraints of `shape` hold for `focus`, whether or not its checks are
    /// listed.
    fn holds(&self, focus: &Term, shape: ShapeId, at: At) -> bool {
        if self.stopped() {
            return false;
        }
        let s = self.shapes.get(shape);
        let keep = self.remembers(shape);
        self.kept_or(
            keep,
            || Node::Term(focus.clone()),
            shape,
            at,
            || {
                let (values, at) = (self.value_nodes(s, focus), at.within(shape));
                s.components
                    .iter()
                    .all(|c| self.component(c, focus, &values, at))
            },
        )
    }

    /// Whether the answers for these shapes are final, so that a negated question has the same
    /// one ([`listed`]).
    fn final_answers(&self, shapes: &[ShapeId]) -> bool {
        !shapes.iter().any(|&s| self.shapes.links(s).reaches_listed)
    }

    /// Whether a node conforms to exactly one shape of `list`.
    fn one_of(
        &self,
        list: &[ShapeId],
        conforms: impl Fn(ShapeId) -> bool,
        fails: impl Fn(ShapeId) -> bool,
    ) -> bool {
        if self.final_answers(list) {
            return list.iter().filter(|s| conforms(**s)).count() == 1;
        }
        let mut sure = list.iter().filter(|s| !fails(**s));
        match (sure.next(), sure.next()) {
            (None, _) => list.iter().any(|s| conforms(*s)),
            (Some(s), None) => conforms(*s),
            _ => false,
        }
    }

    /// The value nodes that conform to a qualified value shape and to none of its siblings.
    fn qualified_count(
        &self,
        shape: ShapeId,
        siblings: &[ShapeId],
        values: &[Term],
        at: At,
    ) -> usize {
        values
            .iter()
            .filter(|v| {
                self.check(v, shape, at)
                    && !siblings.iter().any(|s| self.check(v, *s, at.negated()))
            })
            .count()
    }

    /// The values of `focus` through the other path of a property pair constraint.
    fn objects(&self, focus: &Term, p: &Path) -> Vec<Term> {
        p.values_until(self.data, focus, &|| self.stopped())
    }

    fn component(&self, c: &Component, focus: &Term, values: &[Term], at: At) -> bool {
        let range = |bound: &Term, ok: fn(Ordering) -> bool| {
            values.iter().all(|v| compare(v, bound).is_some_and(ok))
        };
        let conforms = |v: &Term, s: ShapeId| self.check(v, s, at);
        let fails = |v: &Term, s: ShapeId| !self.check(v, s, at.negated());
        match c {
            Component::MinCount(n) => values.len() >= *n,
            Component::MaxCount(n) => values.len() <= *n,
            Component::HasValue(t) => values.contains(t),
            Component::In(set) => values.iter().all(|v| set.contains(v)),
            Component::NodeKind(mask) => values.iter().all(|v| {
                let kind = match v {
                    Term::NamedNode(_) => KIND_IRI,
                    Term::BlankNode(_) => KIND_BLANK,
                    Term::Literal(_) => KIND_LITERAL,
                    Term::Triple(_) => KIND_TRIPLE,
                };
                kind & mask != 0
            }),
            Component::Datatype(types) => values.iter().all(|v| {
                matches!(v, Term::Literal(l) if types.iter().any(|dt| has_datatype(l, dt.as_str())))
            }),
            Component::MinExclusive(b) => range(b, |o| o == Ordering::Greater),
            Component::MinInclusive(b) => range(b, |o| o != Ordering::Less),
            Component::MaxExclusive(b) => range(b, |o| o == Ordering::Less),
            Component::MaxInclusive(b) => range(b, |o| o != Ordering::Greater),
            Component::MinLength(n) => values
                .iter()
                .all(|v| string_of(v).is_some_and(|s| s.chars().count() >= *n)),
            Component::MaxLength(n) => values
                .iter()
                .all(|v| string_of(v).is_some_and(|s| s.chars().count() <= *n)),
            Component::Pattern(re) => values
                .iter()
                .all(|v| string_of(v).is_some_and(|s| self.matches(re, s))),
            Component::LanguageIn(ranges) => values.iter().all(|v| match v {
                Term::Literal(l) => l
                    .language()
                    .is_some_and(|tag| ranges.iter().any(|r| lang_matches(tag, r))),
                _ => false,
            }),
            Component::UniqueLang => {
                let mut seen = FxHashSet::default();
                values.iter().all(|v| match v {
                    Term::Literal(l) => lang_key(l).is_none_or(|k| seen.insert(k)),
                    _ => true,
                })
            }
            Component::Class(classes) => values
                .iter()
                .all(|v| classes.iter().any(|class| self.instance_of(v, class))),
            Component::Equals(p) => {
                let others = self.objects(focus, p);
                others.len() == values.len() && values.iter().all(|v| others.contains(v))
            }
            Component::Disjoint(p) => {
                let others = self.objects(focus, p);
                values.iter().all(|v| !others.contains(v))
            }
            Component::RootClass(classes) => values.iter().all(|v| {
                matches!(v, Term::NamedNode(_))
                    && classes.iter().any(|c| v == c || self.is_subclass(v, c))
            }),
            Component::SingleLine => values.iter().all(|v| match v {
                Term::Literal(l) => !l.value().contains(['\n', '\u{B}', '\u{C}', '\r']),
                _ => true,
            }),
            Component::SomeValue(s) => values.iter().any(|v| conforms(v, *s)),
            Component::ReifierShape {
                shape,
                required,
                path,
            } => values.iter().all(|v| match self.reifiers(path, focus, v) {
                Some(rs) if rs.is_empty() => !required,
                Some(rs) => rs.iter().all(|r| conforms(r, *shape)),
                None => true,
            }),
            Component::UniqueValuesFor { shape, properties } => {
                values.iter().all(|v| self.unique_values(*shape, properties, v))
            }
            Component::SubsetOf(p) => {
                let others = self.objects(focus, p);
                values.iter().all(|v| others.contains(v))
            }
            Component::LessThan(p) | Component::LessThanOrEquals(p) => {
                let strict = matches!(c, Component::LessThan(_));
                let others = self.objects(focus, p);
                values.iter().all(|v| {
                    others.iter().all(|o| match compare(v, o) {
                        Some(Ordering::Less) => true,
                        Some(Ordering::Equal) => !strict,
                        _ => false,
                    })
                })
            }
            Component::Closed { allowed, by_types } => values.iter().all(|v| {
                let typed = self.allowed_by_types(v, by_types.as_deref());
                let mut out = Vec::new();
                self.data.outgoing(v, &mut out);
                out.iter()
                    .all(|(p, _)| allowed.contains(p) || typed.contains(p))
            }),
            Component::Not(s) => values.iter().all(|v| fails(v, *s)),
            Component::And(list) => values.iter().all(|v| list.iter().all(|s| conforms(v, *s))),
            Component::Or(list) => values.iter().all(|v| list.iter().any(|s| conforms(v, *s))),
            Component::Xone(list) => values
                .iter()
                .all(|v| self.one_of(list, |s| conforms(v, s), |s| fails(v, s))),
            Component::Node(s) | Component::Property(s) => values.iter().all(|v| conforms(v, *s)),
            Component::Qualified {
                shape,
                min,
                max,
                siblings,
                ..
            } => {
                let sure = self.final_answers(siblings) && self.final_answers(&[*shape]);
                counts_are_right(sure, *min, *max, |negated| {
                    let at = if negated { at.negated() } else { at };
                    self.qualified_count(*shape, siblings, values, at)
                })
            }
            Component::Sparql(k) => self.sparql_check(*k, focus),
            Component::MemberShape(s) => values.iter().all(|v| {
                well_formed_list(self.data, v).is_some_and(|m| m.iter().all(|m| conforms(m, *s)))
            }),
            Component::MinListLength(n) => values
                .iter()
                .all(|v| well_formed_list(self.data, v).is_some_and(|m| m.len() >= *n)),
            Component::MaxListLength(n) => values
                .iter()
                .all(|v| well_formed_list(self.data, v).is_some_and(|m| m.len() <= *n)),
            Component::UniqueMembers => values.iter().all(|v| {
                well_formed_list(self.data, v).is_some_and(|m| {
                    let mut seen = FxHashSet::default();
                    m.iter().all(|t| seen.insert(t))
                })
            }),
        }
    }
}

/// Whether a count of conforming nodes is within its limits. `count` gives it with the question
/// as asked, or with the negated one: against the maximum. When the answers are `sure`, both are
/// the same.
fn counts_are_right(
    sure: bool,
    min: Option<usize>,
    max: Option<usize>,
    count: impl Fn(bool) -> usize,
) -> bool {
    let n = count(false);
    min.is_none_or(|m| n >= m) && max.is_none_or(|m| if sure { n } else { count(true) } <= m)
}

/// How far [`Validator::explain`] is with one focus node.
struct Explaining {
    depth: usize,
    /// How many details may still be looked for.
    budget: Rc<Cell<usize>>,
    /// The nodes and shapes whose results are being given.
    active: FxHashSet<(Term, ShapeId)>,
    /// What was too deep, to be explained afterwards; `None` for details, which end there.
    left: Option<Vec<(Term, ShapeId)>>,
}

/// The shapes that a constraint checks the value nodes against.
fn nested_shapes(c: &Component) -> &[ShapeId] {
    match c {
        Component::Property(p)
        | Component::Node(p)
        | Component::Not(p)
        | Component::SomeValue(p) => std::slice::from_ref(p),
        Component::Qualified { shape, .. } => std::slice::from_ref(shape),
        Component::And(list) | Component::Or(list) | Component::Xone(list) => list,
        _ => &[],
    }
}

/// Makes one of the entries of the same node and shape, with their times added.
fn merge(level: &mut Vec<(Term, ShapeId, usize)>) {
    let mut times: FxHashMap<(Term, ShapeId), usize> = FxHashMap::default();
    for (node, shape, n) in level.drain(..) {
        let sum = times.entry((node, shape)).or_default();
        *sum = sum.saturating_add(n);
    }
    level.extend(times.into_iter().map(|((node, shape), n)| (node, shape, n)));
}

/// The constants a SPARQL check's query is run with (a component's parameters and
/// `$currentShape`), which messages may name too.
fn constants(check: &crate::shapes::SparqlCheck) -> impl Iterator<Item = (&str, &Term)> {
    check.query.constants.iter().map(|(v, t)| (v.as_str(), t))
}

/// The bindings of a result that its messages name: none when no message has a template,
/// so a check with plain messages keeps nothing per failing row.
fn pick<'t>(
    wanted: &[String],
    bindings: impl Iterator<Item = (&'t str, &'t Term)>,
) -> Vec<(String, Term)> {
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut kept: Vec<(String, Term)> = Vec::new();
    for (name, term) in bindings {
        if wanted.iter().any(|w| w == name) && !kept.iter().any(|(n, _)| n == name) {
            kept.push((name.to_owned(), term.clone()));
        }
    }
    kept
}

/// What `sh:uniqueLang` compares: the language tag in lower case and the base direction
/// (SHACL 1.2: `"A"@ar--ltr` and `"A"@ar--rtl` differ). `None` without a language.
fn lang_key(l: &oxigraph::model::Literal) -> Option<(String, Option<BaseDirection>)> {
    Some((l.language()?.to_ascii_lowercase(), l.direction()))
}
