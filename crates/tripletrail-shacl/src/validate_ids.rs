//! Checking focus nodes by term ids (#711), when the data graph is a graph of the tripletrail
//! store ([`DataGraph::ids`]): paths are followed on ids, and `sh:class`, `sh:hasValue`,
//! `sh:in`, `sh:nodeKind`, `sh:datatype` of inline literals, counts, `sh:equals`,
//! `sh:disjoint`, `sh:subsetOf`, `sh:closed` and the shape-based constraints compare ids, so that the
//! values are not decoded and the focus nodes and predicates not looked up at each step.
//! The other constraints read the values as terms, decoded once per focus node and shape.
//! Equal ids are the same term, so the answer is the term path's ([`Validator::check`]); the
//! report is still written from terms, for the focus nodes that fail.

use super::{At, Node, Validator, counts_are_right};
use crate::graph::IdGraph;
use crate::path::Path;
use crate::shapes::{Component, KIND_BLANK, KIND_IRI, KIND_LITERAL, ShapeId, Target};
use crate::vocab::{rdf, rdfs};
use oxigraph::model::vocab::xsd;
use oxigraph::model::{Term, TermRef};
use rustc_hash::FxHashSet;
use std::cell::OnceCell;
use std::rc::Rc;
use tripletrail_store::{Kind, TermId};

/// A shape's path and constants as ids of the data graph's store; `None` for what the store
/// does not hold (no triple has it).
pub(super) struct IdPlan {
    path: Option<IdPath>,
    /// One per component of the shape, in its order.
    constants: Vec<Constant>,
}

enum Constant {
    None,
    Id(Option<TermId>),
    Set(FxHashSet<TermId>),
    /// The other path of `sh:equals`, `sh:disjoint` or `sh:subsetOf`.
    Path(IdPath),
}

enum IdPath {
    Predicate(Option<TermId>),
    Inverse(Box<IdPath>),
    Sequence(Vec<IdPath>),
    Alternative(Vec<IdPath>),
    ZeroOrMore(Box<IdPath>),
    OneOrMore(Box<IdPath>),
    ZeroOrOne(Box<IdPath>),
}

impl IdPath {
    fn new(ids: &dyn IdGraph, path: &Path) -> Self {
        let list = |l: &[Path]| l.iter().map(|p| Self::new(ids, p)).collect();
        let sub = |p: &Path| Box::new(Self::new(ids, p));
        match path {
            Path::Predicate(p) => Self::Predicate(ids.id_of(p.into())),
            Path::Inverse(p) => Self::Inverse(sub(p)),
            Path::Sequence(l) => Self::Sequence(list(l)),
            Path::Alternative(l) => Self::Alternative(list(l)),
            Path::ZeroOrMore(p) => Self::ZeroOrMore(sub(p)),
            Path::OneOrMore(p) => Self::OneOrMore(sub(p)),
            Path::ZeroOrOne(p) => Self::ZeroOrOne(sub(p)),
        }
    }

    /// Appends the nodes reached from `from` (forwards, or against the path when `!forward`)
    /// to `out`, as [`Path`] does with terms; repeats are removed by the caller.
    /// Ends early, with only some of them, once `stop` says so.
    fn eval(
        &self,
        g: &dyn IdGraph,
        from: &[TermId],
        forward: bool,
        out: &mut Vec<TermId>,
        stop: &dyn Fn() -> bool,
    ) {
        if stop() {
            return;
        }
        match self {
            Self::Predicate(None) => {}
            Self::Predicate(Some(p)) => {
                for &n in from {
                    if stop() {
                        break;
                    }
                    if forward {
                        g.object_ids(n, *p, out);
                    } else {
                        g.subject_ids(*p, n, out);
                    }
                }
            }
            Self::Inverse(p) => p.eval(g, from, !forward, out, stop),
            Self::Sequence(list) => {
                let mut current = from.to_vec();
                let mut next = Vec::new();
                let mut step = |s: &IdPath, current: &mut Vec<TermId>| {
                    next.clear();
                    s.eval(g, current, forward, &mut next, stop);
                    dedup(&mut next);
                    std::mem::swap(current, &mut next);
                    !current.is_empty()
                };
                if forward {
                    for s in list {
                        if !step(s, &mut current) {
                            break;
                        }
                    }
                } else {
                    for s in list.iter().rev() {
                        if !step(s, &mut current) {
                            break;
                        }
                    }
                }
                out.extend(current);
            }
            Self::Alternative(list) => {
                for p in list {
                    p.eval(g, from, forward, out, stop);
                }
            }
            Self::ZeroOrOne(p) => {
                out.extend_from_slice(from);
                p.eval(g, from, forward, out, stop);
            }
            Self::ZeroOrMore(p) | Self::OneOrMore(p) => {
                let mut seen: FxHashSet<TermId> = FxHashSet::default();
                let mut frontier = Vec::new();
                if matches!(self, Self::ZeroOrMore(_)) {
                    frontier.extend(from.iter().copied().filter(|n| seen.insert(*n)));
                    out.extend_from_slice(&frontier);
                } else {
                    let mut first = Vec::new();
                    p.eval(g, from, forward, &mut first, stop);
                    frontier.extend(first.into_iter().filter(|n| seen.insert(*n)));
                    out.extend_from_slice(&frontier);
                }
                let mut next = Vec::new();
                while !frontier.is_empty() {
                    next.clear();
                    p.eval(g, &frontier, forward, &mut next, stop);
                    frontier.clear();
                    for n in next.drain(..) {
                        if seen.insert(n) {
                            out.push(n);
                            frontier.push(n);
                        }
                    }
                }
            }
        }
    }
}

fn dedup(v: &mut Vec<TermId>) {
    if v.len() > 1 {
        v.sort_unstable();
        v.dedup();
    }
}

/// The `sh:nodeKind` bit of an id's kind; `None` for a kind read from the term.
fn kind_bit(id: TermId) -> Option<u8> {
    Some(match id.kind() {
        Kind::Iri => KIND_IRI,
        Kind::Blank => KIND_BLANK,
        Kind::String
        | Kind::LangString
        | Kind::Typed
        | Kind::Geometry
        | Kind::Integer
        | Kind::Boolean
        | Kind::Double
        | Kind::Decimal
        | Kind::DateTime => KIND_LITERAL,
        _ => return None,
    })
}

/// Whether a value of this id has datatype `dt` (as [`crate::value::has_datatype`]), when
/// the id tells: IRIs and blank nodes have none, and the literals stored in the id are in
/// their datatype's lexical space. `None` for a value read from the term.
fn has_datatype(id: TermId, dt: &str) -> Option<bool> {
    let inline = match id.kind() {
        Kind::Iri | Kind::Blank => return Some(false),
        Kind::Integer => xsd::INTEGER,
        Kind::Boolean => xsd::BOOLEAN,
        Kind::Double => xsd::DOUBLE,
        Kind::Decimal => xsd::DECIMAL,
        // Any lexical form is an `xsd:string`'s.
        Kind::String => xsd::STRING,
        _ => return None,
    };
    Some(inline.as_str() == dt)
}

/// A focus node and its value nodes as terms, decoded when a constraint first reads them.
struct Decoded<'v> {
    ids: &'v dyn IdGraph,
    focus: TermId,
    values: &'v [TermId],
    focus_term: OnceCell<Option<Term>>,
    value_terms: OnceCell<Vec<Term>>,
}

impl Decoded<'_> {
    fn focus(&self) -> Option<&Term> {
        self.focus_term
            .get_or_init(|| self.ids.term_of(self.focus))
            .as_ref()
    }

    fn values(&self) -> &[Term] {
        self.value_terms.get_or_init(|| {
            self.values
                .iter()
                .filter_map(|&v| self.ids.term_of(v))
                .collect()
        })
    }
}

impl Validator<'_> {
    /// The id of `focus` in the data graph, when the data graph is read by ids and holds it.
    pub(super) fn focus_id(&self, focus: &Term) -> Option<(&dyn IdGraph, TermId)> {
        let ids = self.data.ids()?;
        Some((ids, ids.id_of(focus.as_ref())?))
    }

    /// Whether `focus` conforms to `shape`: by ids when the data graph is read by ids and
    /// holds the focus node, else by terms.
    pub(super) fn check_any(&self, focus: &Term, shape: ShapeId) -> bool {
        match self.focus_id(focus) {
            Some((ids, id)) => self.check_id(ids, id, shape, At::TOP),
            None => self.check(focus, shape, At::TOP),
        }
    }

    /// [`Validator::focus_nodes`] as ids, in the same order, when the data graph and the
    /// graph of the focus nodes are read by ids of one store and the shape's targets can be
    /// (not SPARQL-based ones, nor a `sh:targetNode` the store does not hold).
    pub(super) fn focus_ids(&self, shape: ShapeId) -> Option<(&dyn IdGraph, Vec<TermId>)> {
        let ids = self.data.ids()?;
        let g = match self.focus_graph {
            None => ids,
            Some(g) => g.ids().filter(|g| {
                g.snapshot()
                    .zip(ids.snapshot())
                    .is_some_and(|(a, b)| a.shares_ids_with(b))
            })?,
        };
        let mut out = Vec::new();
        // Explicit shape targets (SHACL 1.2).
        if let (Some(p), Some(node)) = (
            ids.id_of(crate::vocab::sh::SHAPE.into()),
            ids.id_of(self.shapes.get(shape).node.as_ref()),
        ) {
            g.subject_ids(p, node, &mut out);
        }
        for t in &self.shapes.get(shape).targets {
            match t {
                Target::Node(n) => out.push(ids.id_of(n.as_ref())?),
                Target::Class(c) => {
                    let Some(ty) = self.id_constant(ids, 0, rdf::TYPE.into()) else {
                        continue;
                    };
                    for class in self.subclass_ids(ids, ids.id_of(c.as_ref())) {
                        g.subject_ids(ty, class, &mut out);
                    }
                }
                Target::SubjectsOf(p) | Target::ObjectsOf(p) => {
                    let at = if matches!(t, Target::SubjectsOf(_)) {
                        0
                    } else {
                        2
                    };
                    if let Some(p) = ids.id_of(p.as_ref().into()) {
                        g.with_predicate_ids(p, at, &mut out);
                    }
                }
                Target::Sparql(_) | Target::Where(_) => return None,
            }
        }
        let mut seen = FxHashSet::default();
        out.retain(|&f| seen.insert(f));
        Some((ids, out))
    }

    /// [`Validator::prefetch_for`] on focus nodes given as ids: decoded only when the shapes
    /// have SHACL-SPARQL constraints.
    pub(super) fn prefetch_ids(&self, ids: &dyn IdGraph, shape: ShapeId, foci: &[TermId]) {
        if self.shapes.checks.is_empty() {
            return;
        }
        let terms: Vec<Term> = foci.iter().filter_map(|&f| ids.term_of(f)).collect();
        self.prefetch_for(shape, &terms);
    }

    /// [`Validator::subclasses`] as ids: `c` (when the store holds it) and its subclasses.
    fn subclass_ids(&self, ids: &dyn IdGraph, c: Option<TermId>) -> Vec<TermId> {
        let Some(c) = c else { return Vec::new() };
        let mut out = vec![c];
        let Some(sub) = self.id_constant(ids, 1, rdfs::SUB_CLASS_OF.into()) else {
            return out;
        };
        let mut seen: FxHashSet<TermId> = out.iter().copied().collect();
        let mut next = Vec::new();
        let mut i = 0;
        while i < out.len() {
            next.clear();
            ids.subject_ids(sub, out[i], &mut next);
            for &n in &next {
                if seen.insert(n) {
                    out.push(n);
                }
            }
            i += 1;
        }
        out
    }

    fn plan(&self, ids: &dyn IdGraph, shape: ShapeId) -> Rc<IdPlan> {
        if let Some(Some(p)) = self.id_plans.borrow().get(shape.0 as usize) {
            return Rc::clone(p);
        }
        let s = self.shapes.get(shape);
        let id = |t: TermRef<'_>| Constant::Id(ids.id_of(t));
        let set = |terms: &mut dyn Iterator<Item = TermRef<'_>>| {
            Constant::Set(terms.filter_map(|t| ids.id_of(t)).collect())
        };
        let constants = s
            .components
            .iter()
            .map(|c| match c {
                Component::HasValue(t) => id(t.as_ref()),
                // The classes the store holds (an instance of one it does not hold is none).
                Component::Class(classes) => set(&mut classes.iter().map(Term::as_ref)),
                Component::Equals(p) | Component::Disjoint(p) | Component::SubsetOf(p) => {
                    Constant::Path(IdPath::new(ids, p))
                }
                Component::In(terms) => set(&mut terms.iter().map(Term::as_ref)),
                Component::Closed {
                    allowed,
                    by_types: None,
                } => set(&mut allowed.iter().map(|p| p.as_ref().into())),
                _ => Constant::None,
            })
            .collect();
        let plan = Rc::new(IdPlan {
            path: s.path.as_ref().map(|p| IdPath::new(ids, p)),
            constants,
        });
        let mut plans = self.id_plans.borrow_mut();
        if plans.len() < self.shapes.len() {
            plans.resize_with(self.shapes.len(), || None);
        }
        plans[shape.0 as usize] = Some(Rc::clone(&plan));
        plan
    }

    /// [`Validator::check`] on ids.
    pub(super) fn check_id(
        &self,
        ids: &dyn IdGraph,
        focus: TermId,
        shape: ShapeId,
        at: At,
    ) -> bool {
        if self.shapes.get(shape).deactivated {
            return true;
        }
        self.asked(at);
        if self.shapes.links(shape).listed {
            return self.check_listed_id(focus, shape, at);
        }
        self.holds_id(ids, focus, shape, at)
    }

    /// [`Validator::holds`] on ids.
    pub(super) fn holds_id(
        &self,
        ids: &dyn IdGraph,
        focus: TermId,
        shape: ShapeId,
        at: At,
    ) -> bool {
        let s = self.shapes.get(shape);
        if self.stopped() {
            return false;
        }
        if !s.values.is_empty() || s.default_value.is_some() {
            // Constant value nodes need not be in the store: check this shape on terms.
            return ids
                .term_of(focus)
                .is_some_and(|focus| self.holds(&focus, shape, at));
        }
        let keep = self.remembers(shape);
        self.kept_or(
            keep,
            || Node::Id(focus),
            shape,
            at,
            || self.constraints_hold_id(ids, focus, shape, at.within(shape)),
        )
    }

    fn constraints_hold_id(
        &self,
        ids: &dyn IdGraph,
        focus: TermId,
        shape: ShapeId,
        at: At,
    ) -> bool {
        let s = self.shapes.get(shape);
        let plan = self.plan(ids, shape);
        let values = match &plan.path {
            Some(p) => {
                let mut out = Vec::new();
                p.eval(ids, &[focus], true, &mut out, &|| self.stopped());
                dedup(&mut out);
                out
            }
            None => vec![focus],
        };
        let decoded = Decoded {
            ids,
            focus,
            values: &values,
            focus_term: OnceCell::new(),
            value_terms: OnceCell::new(),
        };
        s.components
            .iter()
            .zip(&plan.constants)
            .all(|(c, k)| self.component_id(ids, c, k, &decoded, at))
    }

    fn component_id(
        &self,
        ids: &dyn IdGraph,
        c: &Component,
        constant: &Constant,
        d: &Decoded<'_>,
        at: At,
    ) -> bool {
        let values = d.values;
        let conforms = |v: TermId, s: ShapeId| self.check_id(ids, v, s, at);
        let fails = |v: TermId, s: ShapeId| !self.check_id(ids, v, s, at.negated());
        let one = match constant {
            Constant::Id(id) => *id,
            _ => None,
        };
        let empty = FxHashSet::default();
        let set = match constant {
            Constant::Set(s) => s,
            _ => &empty,
        };
        // The values of the focus node through the other path of a pair constraint.
        let others = || {
            let mut out = Vec::new();
            if let Constant::Path(p) = constant {
                p.eval(ids, &[d.focus], true, &mut out, &|| self.stopped());
                dedup(&mut out);
            }
            out
        };
        // A constraint that reads values as terms; its focus node always decodes (it is in
        // the store), so the fallback only fails on a corrupt store.
        let by_terms = || {
            d.focus()
                .is_some_and(|focus| self.component(c, focus, d.values(), at))
        };
        match c {
            Component::MinCount(n) => values.len() >= *n,
            Component::MaxCount(n) => values.len() <= *n,
            Component::HasValue(_) => one.is_some_and(|t| values.contains(&t)),
            Component::In(_) => values.iter().all(|v| set.contains(v)),
            Component::NodeKind(mask) => {
                if values.iter().all(|&v| kind_bit(v).is_some()) {
                    values
                        .iter()
                        .all(|&v| kind_bit(v).is_some_and(|k| k & mask != 0))
                } else {
                    by_terms()
                }
            }
            Component::Datatype(types) => {
                let mut rest = false;
                for &v in values {
                    // Of any of the types, none of them, or not known on the id alone.
                    let mut unknown = false;
                    let mut any = false;
                    for dt in types {
                        match has_datatype(v, dt.as_str()) {
                            Some(true) => any = true,
                            Some(false) => {}
                            None => unknown = true,
                        }
                    }
                    if !any {
                        if !unknown {
                            return false;
                        }
                        rest = true;
                    }
                }
                !rest || by_terms()
            }
            Component::Class(_) => values.iter().all(|&v| {
                set.iter()
                    .any(|&class| self.instance_of_id(ids, v, Some(class)))
            }),
            Component::Equals(_) => {
                let others = others();
                others.len() == values.len() && values.iter().all(|v| others.contains(v))
            }
            Component::Disjoint(_) => {
                let others = others();
                values.iter().all(|v| !others.contains(v))
            }
            Component::SubsetOf(_) => {
                let others = others();
                values.iter().all(|v| others.contains(v))
            }
            // By the types of each value: read as terms.
            Component::Closed {
                by_types: Some(_), ..
            } => by_terms(),
            Component::Closed { .. } => {
                let allowed = set;
                let mut out = Vec::new();
                values.iter().all(|&v| {
                    out.clear();
                    ids.predicate_ids(v, &mut out);
                    out.iter().all(|p| allowed.contains(p))
                })
            }
            Component::Not(s) => values.iter().all(|&v| fails(v, *s)),
            Component::And(list) => values.iter().all(|&v| list.iter().all(|s| conforms(v, *s))),
            Component::Or(list) => values.iter().all(|&v| list.iter().any(|s| conforms(v, *s))),
            Component::Xone(list) => values
                .iter()
                .all(|&v| self.one_of(list, |s| conforms(v, s), |s| fails(v, s))),
            Component::Node(s) | Component::Property(s) => values.iter().all(|&v| conforms(v, *s)),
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
                    values
                        .iter()
                        .filter(|&&v| {
                            self.check_id(ids, v, *shape, at)
                                && !siblings
                                    .iter()
                                    .any(|s| self.check_id(ids, v, *s, at.negated()))
                        })
                        .count()
                })
            }
            _ => by_terms(),
        }
    }

    /// [`Validator::instance_of`] on ids; `class` is `None` when the store does not hold it.
    fn instance_of_id(&self, ids: &dyn IdGraph, node: TermId, class: Option<TermId>) -> bool {
        let Some(class) = class else { return false };
        if !matches!(node.kind(), Kind::Iri | Kind::Blank) {
            return false;
        }
        let Some(ty) = self.id_constant(ids, 0, rdf::TYPE.into()) else {
            return false;
        };
        let mut types = Vec::new();
        ids.object_ids(node, ty, &mut types);
        types
            .iter()
            .any(|&t| t == class || self.is_subclass_id(ids, t, class))
    }

    fn is_subclass_id(&self, ids: &dyn IdGraph, t: TermId, class: TermId) -> bool {
        if let Some(&known) = self.id_subclass.borrow().get(&(t, class)) {
            return known;
        }
        let mut found = false;
        if let Some(sub) = self.id_constant(ids, 1, rdfs::SUB_CLASS_OF.into()) {
            let mut seen: FxHashSet<TermId> = FxHashSet::default();
            let mut frontier = vec![t];
            let mut next = Vec::new();
            'search: while !frontier.is_empty() {
                next.clear();
                for &n in &frontier {
                    ids.object_ids(n, sub, &mut next);
                }
                frontier.clear();
                for &n in &next {
                    if n == class {
                        found = true;
                        break 'search;
                    }
                    if seen.insert(n) {
                        frontier.push(n);
                    }
                }
            }
        }
        self.id_subclass.borrow_mut().insert((t, class), found);
        found
    }

    /// The id of `rdf:type` (slot 0) or `rdfs:subClassOf` (slot 1), looked up once.
    fn id_constant(&self, ids: &dyn IdGraph, slot: usize, t: TermRef<'_>) -> Option<TermId> {
        *self.id_vocab[slot].get_or_init(|| ids.id_of(t))
    }
}
