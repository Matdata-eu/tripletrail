//! Refusing writes that break shapes (#1659, step 2 of #1078): the violations a write adds,
//! found in its transaction before the commit.

use crate::data_shapes::{DataShapes, MAX_DATA_SHAPES, Watch};
use crate::validate::Ev;
use crate::{Dataset, DatasetError, Engine, Error};
use oxigraph::model::{
    BlankNode, Graph, GraphName, GraphNameRef, Literal, NamedNode, Term, Triple,
};
use oxigraph::sparql::CancellationToken;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use tripletrail_geo::sync::LockUnpoisoned;
use tripletrail_shacl::vocab::{rdf, sh, ttsh};
use tripletrail_shacl::{
    Added, DataGraph, Inference, Inferred, Path, ShaclError, Shapes, Slow, StoreGraph, Triple3,
    Union, ValidationResult, Validator,
};
use tripletrail_store::{CheckedWrite, Snapshot, StoreError, TermId, UpdateError};

/// The most violations a refusal lists.
const LISTED: usize = 100;

/// Where the shapes come from that writes are checked against ([`Engine::check_writes_with`]).
pub trait WriteShapes: Send + Sync {
    /// A number that changes when the shapes that are not in the data do. Asked for every write.
    fn version(&self) -> u64;

    /// The shapes, those that the data holds (`data`) among them, or why there are none to check
    /// with.
    fn shapes(&self, data: &Graph) -> Result<Graph, String>;
}

/// Shapes that never change.
struct Fixed(Graph);

impl WriteShapes for Fixed {
    fn version(&self) -> u64 {
        0
    }

    fn shapes(&self, _: &Graph) -> Result<Graph, String> {
        Ok(self.0.clone())
    }
}

/// Why a write was refused under [`Engine::check_writes`]. Nothing was written.
#[derive(Debug, Clone, thiserror::Error)]
pub enum WriteRefused {
    #[error("{0}")]
    Violations(AddedViolations),
    /// The time limit of the write passed while it was checked.
    #[error("the write was not made: checking it against the shapes took too long")]
    Cancelled,
    /// A SPARQL query of the shapes failed, or the shapes of the dataset don't compile.
    #[error("the write was not made: it could not be checked against the shapes: {0}")]
    Failed(String),
    /// The write changes the shapes that the data holds into ones that can't be checked.
    #[error("the write was not made: it would leave shapes that writes can't be checked with: {0}")]
    Shapes(String),
}

/// The violations a write would have added.
#[derive(Debug, Clone)]
pub struct AddedViolations {
    /// The first 100.
    pub violations: Vec<AddedViolation>,
    /// How many there are.
    pub count: usize,
    /// Where the write itself names the nodes and values of `violations`.
    written: HashMap<Term, Written>,
}

/// Where a write names a term.
#[derive(Debug, Clone, Default)]
struct Written {
    /// In a quad that it adds.
    added: bool,
    /// The graphs of the quads with it that it removes.
    removed: HashSet<GraphName>,
}

/// One violation a write would have added: a `sh:ValidationResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedViolation {
    pub focus_node: Term,
    /// The resource that was judged, when `focus_node` is another one: a property shape of a
    /// property shape reports the linked node, and the write may have made only the link.
    pub judged_node: Option<Term>,
    /// `sh:resultPath`.
    pub path: Option<Path>,
    pub value: Option<Term>,
    /// The source shape's IRI, a stable one for a blank node.
    pub shape: NamedNode,
    /// `sh:sourceShape`, as the shapes have it.
    pub source_shape: Term,
    /// `sh:sourceConstraintComponent`.
    pub component: Term,
    /// `sh:sourceConstraint`: the `sh:sparql` node of a SPARQL-based constraint.
    pub constraint: Option<Term>,
    pub messages: Vec<Term>,
}

impl AddedViolation {
    fn of(added: Added<'_>) -> Self {
        let Added { judged, result: r } = added;
        Self {
            judged_node: (judged != r.focus_node).then_some(judged),
            focus_node: r.focus_node,
            path: r.result_path.map(Cow::into_owned),
            value: r.value,
            shape: r.source_shape_iri.clone(),
            source_shape: r.source_shape.clone(),
            component: r.source_constraint_component,
            constraint: r.source_constraint,
            messages: r.messages.into_owned(),
        }
    }

    fn terms(&self) -> impl Iterator<Item = &Term> {
        std::iter::once(&self.focus_node)
            .chain(&self.judged_node)
            .chain(&self.value)
    }

    /// Whether its messages may hold values of the data: those of a constraint in SPARQL are
    /// filled in from its solution.
    fn fills_messages(&self) -> bool {
        self.constraint.is_some()
            || match &self.component {
                Term::NamedNode(n) => {
                    !n.as_str().starts_with(sh::NS)
                        || n.as_str().ends_with("#SPARQLConstraintComponent")
                }
                _ => true,
            }
    }
}

impl AddedViolations {
    fn new(added: tripletrail_shacl::AddedViolations<'_>) -> Self {
        let violations: Vec<AddedViolation> =
            added.results.into_iter().map(AddedViolation::of).collect();
        let written = violations
            .iter()
            .flat_map(AddedViolation::terms)
            .map(|t| (t.clone(), Written::default()))
            .collect();
        Self {
            violations,
            count: added.count,
            written,
        }
    }

    /// Notes which of the terms `write` names. What the kept entailment adds is left out: who
    /// writes did not name it.
    fn note(&mut self, write: &CheckedWrite<'_>, inferred: Option<&NamedNode>) {
        let after = write.after();
        let reader = after.reader();
        for ([s, _, o, g], added) in write.changes() {
            let graph = match reader.term(g) {
                _ if g == TermId::DEFAULT_GRAPH => GraphName::DefaultGraph,
                Ok(Term::NamedNode(n)) if inferred == Some(&n) => continue,
                Ok(Term::NamedNode(n)) => n.into(),
                Ok(Term::BlankNode(b)) => b.into(),
                _ => continue,
            };
            for term in [s, o].into_iter().filter_map(|id| reader.term(id).ok()) {
                if let Some(w) = self.written.get_mut(&term) {
                    if added {
                        w.added = true;
                    } else {
                        w.removed.insert(graph.clone());
                    }
                }
            }
        }
    }

    /// The violations as someone may see them who does not read the whole dataset: a node or a
    /// value only when the write names it, in a quad that it adds, or that it removes from a
    /// graph `reads` says they read. A message that may hold one is left out.
    pub fn seen_by(&self, reads: &dyn Fn(GraphNameRef<'_>) -> bool) -> Vec<SeenViolation<'_>> {
        let named = |t: &Term| {
            self.written
                .get(t)
                .is_some_and(|w| w.added || w.removed.iter().any(|g| reads(g.as_ref())))
        };
        self.violations
            .iter()
            .map(|v| SeenViolation {
                focus_node: Some(&v.focus_node).filter(|t| named(t)),
                judged_node: v.judged_node.as_ref().filter(|t| named(t)),
                value: v.value.as_ref().filter(|t| named(t)),
                messages: if v.fills_messages() && !v.terms().all(named) {
                    &[]
                } else {
                    &v.messages
                },
                violation: v,
            })
            .collect()
    }

    /// The violations with everything in them.
    pub fn all(&self) -> Vec<SeenViolation<'_>> {
        self.violations
            .iter()
            .map(|v| SeenViolation {
                focus_node: Some(&v.focus_node),
                judged_node: v.judged_node.as_ref(),
                value: v.value.as_ref(),
                messages: &v.messages,
                violation: v,
            })
            .collect()
    }

    /// The W3C validation report of `seen`, as triples: `ttsh:results` says how many violations
    /// there are, and `ttsh:judgedNode` of a result which resource was judged when
    /// `sh:focusNode` is another one.
    pub fn report(&self, seen: &[SeenViolation<'_>], sink: &mut dyn FnMut(Triple)) {
        let report = BlankNode::default();
        sink(Triple::new(
            report.clone(),
            rdf::TYPE,
            sh::VALIDATION_REPORT,
        ));
        sink(Triple::new(
            report.clone(),
            sh::CONFORMS,
            Literal::from(false),
        ));
        sink(Triple::new(
            report.clone(),
            ttsh::RESULTS,
            Literal::from(i64::try_from(self.count).unwrap_or(i64::MAX)),
        ));
        let severity = Term::from(sh::VIOLATION);
        for s in seen {
            let (v, node) = (s.violation, BlankNode::default());
            sink(Triple::new(report.clone(), sh::RESULT, node.clone()));
            let result = ValidationResult {
                focus_node: v.focus_node.clone(),
                result_path: v.path.as_ref().map(Cow::Borrowed),
                value: s.value.cloned(),
                source_shape: &v.source_shape,
                source_shape_iri: &v.shape,
                source_constraint_component: v.component.clone(),
                source_constraint: v.constraint.clone(),
                severity: &severity,
                messages: Cow::Borrowed(s.messages),
                details: Vec::new(),
            };
            result.write(&node, &mut |t| {
                if s.focus_node.is_some() || t.predicate != sh::FOCUS_NODE {
                    sink(t);
                }
            });
            if let Some(judged) = s.judged_node {
                sink(Triple::new(node, ttsh::JUDGED_NODE, judged.clone()));
            }
        }
    }
}

/// An [`AddedViolation`] as its reader may see it ([`AddedViolations::seen_by`]).
#[derive(Debug, Clone, Copy)]
pub struct SeenViolation<'a> {
    pub focus_node: Option<&'a Term>,
    pub judged_node: Option<&'a Term>,
    pub value: Option<&'a Term>,
    pub messages: &'a [Term],
    violation: &'a AddedViolation,
}

impl<'a> SeenViolation<'a> {
    /// `sh:resultPath`, in SPARQL syntax.
    pub fn path(&self) -> Option<String> {
        self.violation.path.as_ref().map(Path::to_sparql)
    }

    /// The source shape's IRI, a stable one for a blank node.
    pub fn shape(&self) -> &'a NamedNode {
        &self.violation.shape
    }

    /// `sh:sourceConstraintComponent`.
    pub fn component(&self) -> &'a Term {
        &self.violation.component
    }
}

/// Without a node or a value: who writes may not read them all, and this text goes into errors
/// and logs.
impl std::fmt::Display for AddedViolations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = if self.count == 1 { "" } else { "s" };
        write!(
            f,
            "the write adds {} violation{s} of the shapes",
            self.count
        )?;
        if let Some(v) = self.violations.first() {
            write!(f, ": {} of {}", v.component, v.shape)?;
        }
        if self.count > 1 {
            write!(f, ", and {} more", self.count - 1)?;
        }
        Ok(())
    }
}

impl Error {
    /// Why the write was refused, when [`Engine::check_writes`] refused it.
    pub fn write_refused(&self) -> Option<&WriteRefused> {
        match self {
            Self::Dataset(
                DatasetError::Store(StoreError::Refused(e))
                | DatasetError::StoreUpdate(UpdateError::Store(StoreError::Refused(e))),
            ) => e.downcast_ref(),
            _ => None,
        }
    }
}

/// What [`Engine::check_writes`] checks writes with. It holds an engine, so the store's check
/// refers to it weakly: the engine that set it (and its clones) keep it.
pub(crate) struct Checker {
    /// Without a checker of its own.
    engine: Engine,
    source: Arc<dyn WriteShapes>,
    /// How SPARQL constraints may name the shapes, as `$shapesGraph`.
    name: NamedNode,
    kept: Mutex<Option<Kept>>,
    /// Runs of the rules and compilations of the shapes, for tests.
    rule_runs: AtomicU64,
    compiled: AtomicU64,
}

/// The compiled shapes, and the data they are the shapes of.
struct Kept {
    shapes: Arc<Compiled>,
    /// The generations of the store that hold the same shapes: that of the last write checked
    /// and, when it passed, the one its commit makes. Another one means that something wrote
    /// past the check: a follower that applied its leader's log.
    generations: std::ops::RangeInclusive<u64>,
}

struct Compiled {
    /// With the functions of the shapes.
    engine: Engine,
    shapes: Shapes,
    graph: Graph,
    /// [`WriteShapes::version`] they were made at.
    version: u64,
    /// The part of `graph` that the data holds.
    data: DataShapes,
    watch: Watch,
    /// [`Shapes::rules_read`] and [`Shapes::constraints_read`].
    rules_read: Option<BTreeSet<String>>,
    constraints_read: Option<BTreeSet<String>>,
}

thread_local! {
    /// The time limit of the write this thread makes ([`Engine::limit_check`]).
    static LIMIT: RefCell<Option<CancellationToken>> = const { RefCell::new(None) };
}

/// Puts back the time limit of an outer write.
pub(crate) struct Limit(
    Option<CancellationToken>,
    #[expect(dead_code, reason = "kept until the write is over")]
    tripletrail_store::entail::Limited,
);

impl Drop for Limit {
    fn drop(&mut self) {
        LIMIT.with(|l| *l.borrow_mut() = self.0.take());
    }
}

impl Engine {
    /// Refuses every later write that adds a violation of `shapes` ([`Error::write_refused`]),
    /// or none (`None`). The data checked is what queries read as the default graph: the
    /// default graph, or every graph with a union default graph. Violations that are there
    /// already refuse nothing, nor do results of another severity than `sh:Violation`. A bulk
    /// load is one transaction, of at most 100,000 quads.
    ///
    /// The check lasts as long as this engine or a clone of it, and is not saved. Only on the
    /// tripletrail store.
    pub fn check_writes(&self, shapes: Option<&Graph>) -> Result<(), Error> {
        match shapes {
            Some(graph) => self
                .check_writes_with(Arc::new(Fixed(graph.clone())))
                .map(|_| ()),
            None => {
                self.checked_store()?.set_write_check(None);
                *self.write_check.lock_unpoisoned() = None;
                Ok(())
            }
        }
    }

    /// [`Engine::check_writes`] with shapes that may change: those of `source` as they are when
    /// a write is made, and those in the data as they were before it. A write that leaves
    /// shapes in the data that don't compile is refused too. Fails, and checks nothing, when
    /// the shapes don't compile now. Returns the shapes that can make a write slow.
    pub fn check_writes_with(
        &self,
        source: Arc<dyn WriteShapes>,
    ) -> Result<Vec<(NamedNode, Slow)>, Error> {
        let store = self.checked_store()?;
        let checker = self.checker(source);
        let generation = store.generation();
        let shapes = checker
            .current(&store.snapshot(), generation, &checker.engine)
            .map_err(|e| Error::Request(e.to_string()))?;
        let slow = shapes
            .shapes
            .slow()
            .into_iter()
            .map(|(shape, why)| (shape.clone(), why))
            .collect();
        self.install(store, checker);
        Ok(slow)
    }

    /// [`Engine::check_writes_with`] without a look at the shapes, for a dataset that was
    /// checked before it was closed: when they don't compile now, every write is refused.
    pub fn check_writes_from_now(&self, source: Arc<dyn WriteShapes>) -> Result<(), Error> {
        let store = self.checked_store()?;
        self.install(store, self.checker(source));
        Ok(())
    }

    fn checked_store(&self) -> Result<&tripletrail_store::Store, Error> {
        match &self.store {
            Dataset::TripleTrail(store) => Ok(store),
            Dataset::Oxigraph(_) => Err(Error::Request(
                "Checking writes needs the tripletrail store".to_owned(),
            )),
        }
    }

    fn checker(&self, source: Arc<dyn WriteShapes>) -> Arc<Checker> {
        Arc::new(Checker {
            engine: Engine {
                write_check: Arc::default(),
                cancellation: None,
                ..self.clone()
            },
            source,
            name: NamedNode::new_unchecked("urn:tripletrail:shacl:write-check"),
            kept: Mutex::default(),
            rule_runs: AtomicU64::new(0),
            compiled: AtomicU64::new(0),
        })
    }

    fn install(&self, store: &tripletrail_store::Store, checker: Arc<Checker>) {
        let weak: Weak<Checker> = Arc::downgrade(&checker);
        store.set_write_check(Some(Arc::new(move |write| {
            // Never let a write pass because nobody is left to check it.
            let refused = match weak.upgrade() {
                Some(checker) => checker.check(write),
                None => Err(WriteRefused::Failed("the dataset was closed".to_owned())),
            };
            refused.map_err(Into::into)
        })));
        *self.write_check.lock_unpoisoned() = Some(checker);
    }

    /// How often the check of writes ran the rules of the shapes and compiled the shapes, for
    /// tests.
    #[doc(hidden)]
    pub fn write_check_work(&self) -> Option<(u64, u64)> {
        let checker = self.write_check.lock_unpoisoned();
        let of = |n: &AtomicU64| n.load(Ordering::Relaxed);
        checker
            .as_ref()
            .map(|c| (of(&c.rule_runs), of(&c.compiled)))
    }

    /// Whether writes are checked ([`Engine::check_writes`]), so that a load of more than
    /// [`tripletrail_store::Store::LARGEST_CHECKED_LOAD`] quads is refused.
    pub fn checks_writes(&self) -> bool {
        matches!(&self.store, Dataset::TripleTrail(s) if s.checks_writes())
    }

    /// While it lives, the check of a write on this thread, and the entailment that it leads
    /// to, stop with this engine's token.
    pub(crate) fn limit_check(&self) -> Limit {
        let entailment = self.cancellation.clone().map(|token| {
            Arc::new(move || token.is_cancelled()) as tripletrail_store::entail::WriteCancelled
        });
        Limit(
            LIMIT.with(|l| l.replace(self.cancellation.clone())),
            tripletrail_store::entail::stop_writes_with(entailment),
        )
    }
}

impl Checker {
    fn check(&self, write: &CheckedWrite<'_>) -> Result<(), WriteRefused> {
        let limit = LIMIT.with(|l| l.borrow().clone());
        let limited = |engine: &Engine| match &limit {
            Some(token) => engine.with_cancellation_token(token.clone()),
            None => engine.clone(),
        };
        let (before, after) = (write.before(), write.after());
        // The writer lock is held: this is the generation of `before`.
        let generation = match &self.engine.store {
            Dataset::TripleTrail(store) => store.generation(),
            Dataset::Oxigraph(_) => 0,
        };
        let shapes = self.current(&before, generation, &limited(&self.engine))?;
        // The shapes the write leaves are the next write's. They must compile, or no write
        // could be checked any more. They are not kept: this write may still fail.
        let touched = shapes.touched(write, &after)?;
        if touched {
            let engine = limited(&self.engine);
            let data = data_shapes(&engine, &after)?;
            self.compile(data, shapes.version).map_err(|e| match e {
                WriteRefused::Failed(why) => WriteRefused::Shapes(why),
                e => e,
            })?;
        }
        self.judge(&shapes, &limited(&shapes.engine), write, before, after)?;
        *self.kept.lock_unpoisoned() = (!touched).then(|| Kept {
            shapes,
            generations: generation..=generation + 1,
        });
        Ok(())
    }

    /// The shapes as they are at `generation`, whose data is `view`.
    fn current(
        &self,
        view: &Snapshot,
        generation: u64,
        engine: &Engine,
    ) -> Result<Arc<Compiled>, WriteRefused> {
        let mut kept = self.kept.lock_unpoisoned();
        let version = self.source.version();
        if let Some(k) = kept.as_ref()
            && k.shapes.version == version
            && k.generations.contains(&generation)
        {
            return Ok(Arc::clone(&k.shapes));
        }
        let data = data_shapes(engine, view)?;
        let shapes = match kept.take() {
            Some(k) if k.shapes.version == version && k.shapes.data == data => k.shapes,
            _ => Arc::new(self.compile(data, version)?),
        };
        *kept = Some(Kept {
            shapes: Arc::clone(&shapes),
            generations: generation..=generation,
        });
        Ok(shapes)
    }

    fn compile(&self, data: DataShapes, version: u64) -> Result<Compiled, WriteRefused> {
        let failed = |e: &dyn std::fmt::Display| WriteRefused::Failed(e.to_string());
        if data.cut {
            return Err(failed(&format!(
                "the data holds more than the {MAX_DATA_SHAPES} node shapes that are read of it"
            )));
        }
        self.compiled.fetch_add(1, Ordering::Relaxed);
        let graph = self
            .source
            .shapes(&data.graph)
            .map_err(WriteRefused::Failed)?;
        let shapes = Shapes::compile(&graph as &dyn DataGraph).map_err(|e| failed(&e))?;
        let engine = self
            .engine
            .with_functions_from(graph.iter().map(|t| t.into_owned()))
            .map_err(|e| failed(&e))?;
        Ok(Compiled {
            engine,
            version,
            watch: Watch::new(&data),
            rules_read: shapes.rules_read(),
            constraints_read: shapes.constraints_read(),
            data,
            shapes,
            graph,
        })
    }

    /// Refuses the write when it adds a violation of `shapes`.
    fn judge(
        &self,
        shapes: &Compiled,
        engine: &Engine,
        write: &CheckedWrite<'_>,
        before: Snapshot,
        after: Snapshot,
    ) -> Result<(), WriteRefused> {
        let union = engine.union_default_graph();
        let changes: Vec<[TermId; 4]> = write
            .changes()
            .map(|(q, _)| q)
            .filter(|q| union || q[3] == TermId::DEFAULT_GRAPH)
            .collect();
        if changes.is_empty() {
            return Ok(());
        }
        let reader = after.reader();
        let mut changed: Vec<Triple3> = Vec::with_capacity(changes.len());
        for [s, p, o, _] in changes {
            let read = |id| {
                reader
                    .term(id)
                    .map_err(|e| WriteRefused::Failed(e.to_string()))
            };
            if let Term::NamedNode(p) = read(p)? {
                changed.push((read(s)?, p, read(o)?));
            }
        }
        drop(reader);

        let graph = (!union).then_some(GraphNameRef::DefaultGraph);
        let (old, new) = (
            StoreGraph::of_snapshot(&before, graph),
            StoreGraph::of_snapshot(&after, graph),
        );
        let (old_ev, new_ev) = (Ev::on(engine, before), Ev::on(engine, after));
        let cancelled = || engine.is_cancelled();
        let run = |old: &dyn DataGraph, new: &dyn DataGraph, changed: &[Triple3]| {
            let added = shapes
                .shapes
                .added_violations(
                    &self.validator(shapes, old, &old_ev),
                    &self.validator(shapes, new, &new_ev),
                    changed,
                    LISTED,
                    &cancelled,
                )
                .map_err(|e| refusal(e, engine))?;
            if added.count == 0 {
                return Ok(());
            }
            let mut added = AddedViolations::new(added);
            let inferred = engine.kept_entailment().map(|(graph, _)| graph);
            added.note(write, inferred.as_ref());
            Err(WriteRefused::Violations(added))
        };
        if shapes.shapes.has_rules() {
            // What the rules infer is validated too.
            let reads = |of: &Option<BTreeSet<String>>| {
                of.as_ref()
                    .is_none_or(|of| changed.iter().any(|(_, p, _)| of.contains(p.as_str())))
            };
            if !reads(&shapes.rules_read) {
                if !reads(&shapes.constraints_read) {
                    return Ok(());
                }
                // They infer the same before and after: a triple of it that the write adds or
                // removes as data is in one graph's data and in the other's inferred.
                let all = self.infer(shapes, &old, &old_ev, true)?;
                let beside = |data: &StoreGraph| {
                    let mut out = Inferred::new();
                    for t in all.iter() {
                        let (s, o) = (t.subject.clone().into(), &t.object);
                        if !data.contains(&s, t.predicate.as_ref(), o) {
                            out.insert(t);
                        }
                    }
                    out
                };
                let (was, is) = (beside(&old), beside(&new));
                return run(&Union(vec![&old, &was]), &Union(vec![&new, &is]), &changed);
            }
            let (was, is) = (
                self.infer(shapes, &old, &old_ev, false)?,
                self.infer(shapes, &new, &new_ev, false)?,
            );
            let (a, b): (HashSet<&Triple>, HashSet<&Triple>) =
                (was.iter().collect(), is.iter().collect());
            changed.extend(a.symmetric_difference(&b).map(|t| {
                (
                    t.subject.clone().into(),
                    t.predicate.clone(),
                    t.object.clone(),
                )
            }));
            return run(&Union(vec![&old, &was]), &Union(vec![&new, &is]), &changed);
        }
        if shapes.shapes.uses_sparql() {
            // Its queries look terms up in the store, which takes the dictionary's lock.
            return run(&old, &new, &changed);
        }
        old.read(|old| new.read(|new| run(old, new, &changed)))
    }

    fn validator<'a>(
        &'a self,
        shapes: &'a Compiled,
        data: &'a dyn DataGraph,
        ev: &'a Ev<'_>,
    ) -> Validator<'a> {
        Validator::new(&shapes.shapes, data)
            .with_evaluator(ev)
            .with_shapes_graph(&self.name, &shapes.graph)
    }

    /// What the rules infer from `data`, with `existing` also what is in it already.
    fn infer(
        &self,
        shapes: &Compiled,
        data: &StoreGraph,
        ev: &Ev<'_>,
        existing: bool,
    ) -> Result<Inferred, WriteRefused> {
        self.rule_runs.fetch_add(1, Ordering::Relaxed);
        Inference::new(&shapes.shapes, data)
            .with_evaluator(ev)
            .with_shapes_graph(&self.name, &shapes.graph)
            .with_existing(existing)
            .run()
            .map_err(|e| refusal(e, ev.engine))
    }
}

impl Compiled {
    /// Whether the write may change the shapes that the data holds, in any graph.
    fn touched(&self, write: &CheckedWrite<'_>, after: &Snapshot) -> Result<bool, WriteRefused> {
        let reader = after.reader();
        let read = |id| {
            reader
                .term(id)
                .map_err(|e| WriteRefused::Failed(e.to_string()))
        };
        // Per predicate: whether it makes its subject a shape, with which object.
        let mut declares: HashMap<TermId, Option<Option<Term>>> = HashMap::new();
        for ([s, p, o, _], _) in write.changes() {
            let declares = match declares.entry(p) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(match read(p)? {
                    Term::NamedNode(p) => Watch::declares(&p),
                    _ => None,
                }),
            };
            let shape = match declares {
                None => false,
                Some(None) => true,
                Some(Some(object)) => read(o)? == *object,
            };
            if shape || (!self.watch.is_empty() && self.watch.holds(&read(s)?)) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn data_shapes(engine: &Engine, view: &Snapshot) -> Result<DataShapes, WriteRefused> {
    engine.data_shapes_in(view).map_err(|e| {
        if engine.is_cancelled() {
            WriteRefused::Cancelled
        } else {
            WriteRefused::Failed(e.to_string())
        }
    })
}

/// A query stopped by the time limit fails like any other.
fn refusal(e: ShaclError, engine: &Engine) -> WriteRefused {
    match e {
        ShaclError::Cancelled => WriteRefused::Cancelled,
        _ if engine.is_cancelled() => WriteRefused::Cancelled,
        e => WriteRefused::Failed(e.to_string()),
    }
}
