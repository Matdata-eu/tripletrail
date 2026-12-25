//! Refusing writes that break shapes (#1659, step 2 of #1078): the violations a write adds,
//! found in its transaction before the commit.

use crate::validate::Ev;
use crate::{Dataset, DatasetError, Engine, Error};
use oxigraph::model::{Graph, GraphNameRef, NamedNode, Term, Triple};
use oxigraph::sparql::CancellationToken;
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{Arc, Weak};
use tripletrail_geo::sync::LockUnpoisoned;
use tripletrail_shacl::{
    DataGraph, Inference, Inferred, ShaclError, Shapes, StoreGraph, Triple3, Union, Validator,
};
use tripletrail_store::{CheckedWrite, StoreError, TermId, UpdateError};

/// The most violations a refusal lists.
const LISTED: usize = 100;

/// Why a write was refused under [`Engine::check_writes`]. Nothing was written.
#[derive(Debug, Clone, thiserror::Error)]
pub enum WriteRefused {
    #[error("{0}")]
    Violations(AddedViolations),
    /// The time limit of the write passed while it was checked.
    #[error("the write was not made: checking it against the shapes took too long")]
    Cancelled,
    /// A SPARQL query of the shapes failed.
    #[error("the write was not made: it could not be checked against the shapes: {0}")]
    Failed(String),
}

/// The violations a write would have added.
#[derive(Debug, Clone)]
pub struct AddedViolations {
    /// The first 100.
    pub violations: Vec<AddedViolation>,
    /// How many there are.
    pub count: usize,
}

/// One violation a write would have added: a `sh:ValidationResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedViolation {
    pub focus_node: Term,
    /// `sh:resultPath`, in SPARQL syntax.
    pub path: Option<String>,
    pub value: Option<Term>,
    /// The source shape's IRI, a stable one for a blank node.
    pub shape: NamedNode,
    /// `sh:sourceConstraintComponent`.
    pub component: Term,
    pub messages: Vec<Term>,
}

impl std::fmt::Display for AddedViolations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = if self.count == 1 { "" } else { "s" };
        write!(
            f,
            "the write adds {} violation{s} of the shapes",
            self.count
        )?;
        if let Some(v) = self.violations.first() {
            write!(
                f,
                ": {} breaks {} of {}",
                v.focus_node, v.component, v.shape
            )?;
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
    shapes: Shapes,
    /// The graph the shapes are from, which SPARQL constraints may read as `$shapesGraph`.
    graph: Graph,
    name: NamedNode,
}

thread_local! {
    /// The time limit of the write this thread makes ([`Engine::limit_check`]).
    static LIMIT: RefCell<Option<CancellationToken>> = const { RefCell::new(None) };
}

/// Puts back the time limit of an outer write.
pub(crate) struct Limit(Option<CancellationToken>);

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
    /// tripletrail store. Internal until datasets have a setting for it (#1078).
    #[doc(hidden)]
    pub fn check_writes(&self, shapes: Option<&Graph>) -> Result<(), Error> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Err(Error::Request(
                "Checking writes needs the tripletrail store".to_owned(),
            ));
        };
        let Some(graph) = shapes else {
            store.set_write_check(None);
            *self.write_check.lock_unpoisoned() = None;
            return Ok(());
        };
        let engine = self
            .with_functions_from(graph.iter().map(|t| t.into_owned()))
            .map_err(|e| Error::Request(e.to_string()))?;
        let checker = Arc::new(Checker {
            engine: Engine {
                write_check: Arc::default(),
                cancellation: None,
                ..engine
            },
            shapes: Shapes::compile(graph as &dyn DataGraph)
                .map_err(crate::validate::ShaclError::from)?,
            graph: graph.clone(),
            name: NamedNode::new_unchecked("urn:tripletrail:shacl:write-check"),
        });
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
        Ok(())
    }

    /// Whether writes are checked ([`Engine::check_writes`]), so that a load of more than
    /// [`tripletrail_store::Store::LARGEST_CHECKED_LOAD`] quads is refused.
    pub fn checks_writes(&self) -> bool {
        matches!(&self.store, Dataset::TripleTrail(s) if s.checks_writes())
    }

    /// While it lives, the check of a write on this thread stops with this engine's token.
    pub(crate) fn limit_check(&self) -> Limit {
        Limit(LIMIT.with(|l| l.replace(self.cancellation.clone())))
    }
}

impl Checker {
    fn check(&self, write: &CheckedWrite<'_>) -> Result<(), WriteRefused> {
        let limit = LIMIT.with(|l| l.borrow().clone());
        let engine = match &limit {
            Some(token) => &self.engine.with_cancellation_token(token.clone()),
            None => &self.engine,
        };
        let union = engine.union_default_graph();
        let changes: Vec<[TermId; 4]> = write
            .changes()
            .map(|(q, _)| q)
            .filter(|q| union || q[3] == TermId::DEFAULT_GRAPH)
            .collect();
        if changes.is_empty() {
            return Ok(());
        }
        let (before, after) = (write.before(), write.after());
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
            let added = self
                .shapes
                .added_violations(
                    &self.validator(old, &old_ev),
                    &self.validator(new, &new_ev),
                    changed,
                    LISTED,
                    &cancelled,
                )
                .map_err(|e| refusal(e, engine))?;
            if added.count == 0 {
                return Ok(());
            }
            Err(WriteRefused::Violations(AddedViolations {
                count: added.count,
                violations: added
                    .results
                    .into_iter()
                    .map(|r| AddedViolation {
                        path: r.result_path.as_ref().map(|p| p.to_sparql()),
                        shape: r.source_shape_iri.clone(),
                        component: r.source_constraint_component,
                        messages: r.messages.into_owned(),
                        focus_node: r.focus_node,
                        value: r.value,
                    })
                    .collect(),
            }))
        };
        if self.shapes.has_rules() {
            // What the rules infer is validated too, and any write may change it.
            let (was, is) = (self.infer(&old, &old_ev)?, self.infer(&new, &new_ev)?);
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
        if self.shapes.uses_sparql() {
            // Its queries look terms up in the store, which takes the dictionary's lock.
            return run(&old, &new, &changed);
        }
        old.read(|old| new.read(|new| run(old, new, &changed)))
    }

    fn validator<'a>(&'a self, data: &'a dyn DataGraph, ev: &'a Ev<'_>) -> Validator<'a> {
        Validator::new(&self.shapes, data)
            .with_evaluator(ev)
            .with_shapes_graph(&self.name, &self.graph)
    }

    fn infer(&self, data: &StoreGraph, ev: &Ev<'_>) -> Result<Inferred, WriteRefused> {
        Inference::new(&self.shapes, data)
            .with_evaluator(ev)
            .with_shapes_graph(&self.name, &self.graph)
            .run()
            .map_err(|e| refusal(e, ev.engine))
    }
}

/// A query stopped by the time limit fails like any other.
fn refusal(e: ShaclError, engine: &Engine) -> WriteRefused {
    match e {
        ShaclError::Cancelled => WriteRefused::Cancelled,
        _ if engine.is_cancelled() => WriteRefused::Cancelled,
        e => WriteRefused::Failed(e.to_string()),
    }
}
