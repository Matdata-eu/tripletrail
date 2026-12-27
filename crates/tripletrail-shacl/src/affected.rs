//! The focus nodes whose validation a write can change: what to judge again after a change,
//! instead of the whole data graph (#1658, step 1 of #1078).
//!
//! A shape's result for a focus node changes only when a triple it reads was added or removed.
//! Every predicate a shape reads is read at some step of a path, so a changed triple of that
//! predicate gives a node at that step (its subject, or its object for an inverse step), and
//! the steps before it, walked back, give the focus nodes. The walk reads the graph before and
//! after the change, since a focus node may reach the node in only one of them.

use crate::graph::{DataGraph, Triple3};
use crate::path::Path;
use crate::rules::{meets, query_reads, triple_key};
use crate::shapes::{Component, Shape, ShapeId, Shapes, Target};
use crate::sparql::ShapeQuery;
use crate::validate::Validator;
use crate::vocab::{rdf, rdfs, sh};
use oxigraph::model::{Graph, NamedNode, NamedNodeRef, Term};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::rc::Rc;

/// More focus nodes than this for one shape are all its targets.
const MAX_FOCUS_NODES: usize = 65_536;

/// The nodes of one shape to judge again after a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Foci {
    /// All its targets, in the graph before the change and in the graph after it.
    All,
    /// These nodes, as far as they are its targets ([`Validator::is_target`]) before the change
    /// or after it: a node may have become a target, or no longer be one. Note that for an
    /// `sh:targetWhere`, `is_target` does not ask whether the node is in the graph.
    Nodes(FxHashSet<Term>),
}

impl Shapes {
    /// The focus nodes whose results a change can alter, per shape with targets; a shape that
    /// is left out gives the same results as before. `before` and `after` are the data graph
    /// without and with the change, and `changed` the triples it added or removed (with those
    /// that rules infer, when the data graph has them).
    ///
    /// The set can hold nodes whose results stay the same. It never misses one whose results
    /// differ, except through a SPARQL query that reads something else than the data graph:
    /// another graph (`GRAPH`), or an endpoint (`SERVICE`).
    pub fn affected<'t>(
        &self,
        before: &dyn DataGraph,
        after: &dyn DataGraph,
        changed: impl IntoIterator<Item = &'t Triple3>,
    ) -> Vec<(ShapeId, Foci)> {
        let mut changes = Changes::default();
        for (s, p, o) in changed {
            changes.keys.insert(triple_key(p, o));
            changes
                .by_predicate
                .entry(p.clone())
                .or_default()
                .push((s, o));
        }
        if changes.by_predicate.is_empty() {
            return Vec::new();
        }
        let mut targeted = Validator::new(self, before).targeted().to_vec();
        targeted.extend(Validator::new(self, after).targeted());
        targeted.sort_unstable();
        targeted.dedup();

        let mut walk = Walk {
            shapes: self,
            graphs: [before, after],
            changes,
            known: FxHashMap::default(),
            new: FxHashMap::default(),
            active: FxHashSet::default(),
        };
        let mut out = walk.round(&targeted);
        // Shapes that refer to themselves: each round walks the nodes that the one before was
        // the first to find once more around, until there are none, so that a long chain is
        // walked once.
        let whole: FxHashSet<ShapeId> = unbounded(&walk.known).collect();
        let mut all: FxHashMap<ShapeId, FxHashSet<Term>> = FxHashMap::default();
        loop {
            // Too many nodes, or any: then so are those of the shapes that hang on them.
            if unbounded(&walk.known).any(|id| self.links(id).recursive || !whole.contains(&id)) {
                return targeted.into_iter().map(|id| (id, Foci::All)).collect();
            }
            let mut any = false;
            walk.new.clear();
            for (id, nodes) in std::mem::take(&mut walk.known) {
                if !self.links(id).recursive {
                    continue;
                }
                let all = all.entry(id).or_default();
                let new: FxHashSet<Term> = nodes
                    .iter()
                    .flatten()
                    .filter(|n| all.insert((*n).clone()))
                    .cloned()
                    .collect();
                any |= !new.is_empty();
                walk.new.insert(id, Rc::new(Some(new)));
            }
            if all.values().any(|all| all.len() > MAX_FOCUS_NODES) {
                return targeted.into_iter().map(|id| (id, Foci::All)).collect();
            }
            if !any {
                return found(out);
            }
            for ((_, all), (_, more)) in out.iter_mut().zip(walk.round(&targeted)) {
                *all = all.take().and_then(|mut all| {
                    add(&mut all, more?)?;
                    Some(all)
                });
            }
        }
    }
}

/// The shapes that any node may conform to differently.
fn unbounded(known: &FxHashMap<ShapeId, Rc<Nodes>>) -> impl Iterator<Item = ShapeId> {
    let any = known.iter().filter(|(_, nodes)| nodes.is_none());
    any.map(|(id, _)| *id)
}

/// The shapes with nodes to judge again.
fn found(nodes: Vec<(ShapeId, Nodes)>) -> Vec<(ShapeId, Foci)> {
    nodes
        .into_iter()
        .filter_map(|(id, nodes)| match nodes {
            None => Some((id, Foci::All)),
            Some(nodes) => (!nodes.is_empty()).then_some((id, Foci::Nodes(nodes))),
        })
        .collect()
}

/// A set of nodes, or `None` for any node: what cannot be walked back, or too many.
type Nodes = Option<FxHashSet<Term>>;

/// Adds `more` to `nodes`; `None` when that makes too many.
fn add(nodes: &mut FxHashSet<Term>, more: impl IntoIterator<Item = Term>) -> Option<()> {
    for n in more {
        nodes.insert(n);
        if nodes.len() > MAX_FOCUS_NODES {
            return None;
        }
    }
    Some(())
}

#[derive(Default)]
struct Changes<'a> {
    by_predicate: FxHashMap<NamedNode, Vec<(&'a Term, &'a Term)>>,
    /// The predicates, and the classes of changed types, as SPARQL queries read them.
    keys: BTreeSet<String>,
}

impl<'a> Changes<'a> {
    fn of(&self, p: NamedNodeRef<'_>) -> &[(&'a Term, &'a Term)] {
        self.by_predicate
            .get(&p.into_owned())
            .map_or(&[], Vec::as_slice)
    }

    fn subjects(&self, p: NamedNodeRef<'_>) -> impl Iterator<Item = Term> {
        self.of(p).iter().map(|(s, _)| (*s).clone())
    }

    fn objects(&self, p: NamedNodeRef<'_>) -> impl Iterator<Item = Term> {
        self.of(p).iter().map(|(_, o)| (*o).clone())
    }
}

struct Walk<'a> {
    shapes: &'a Shapes,
    /// The data graph before and after the change.
    graphs: [&'a dyn DataGraph; 2],
    changes: Changes<'a>,
    /// Per shape, the nodes whose conformance to it may differ, as found in this round.
    known: FxHashMap<ShapeId, Rc<Nodes>>,
    /// Those that the round before was the first to find, read where a shape refers to itself.
    new: FxHashMap<ShapeId, Rc<Nodes>>,
    /// The shapes being walked.
    active: FxHashSet<ShapeId>,
}

impl Walk<'_> {
    fn round(&mut self, targeted: &[ShapeId]) -> Vec<(ShapeId, Nodes)> {
        targeted
            .iter()
            .map(|&id| (id, self.targets_or_results(id)))
            .collect()
    }

    /// The nodes that may have become or stopped being a target of a shape, or whose
    /// conformance to it may differ.
    fn targets_or_results(&mut self, id: ShapeId) -> Nodes {
        if self.shapes.get(id).deactivated {
            return Some(FxHashSet::default());
        }
        let mut out = self.targets(id)?;
        self.add_conformance(id, &mut out)?;
        Some(out)
    }

    /// The nodes that may have become or stopped being a target of a shape.
    fn targets(&mut self, id: ShapeId) -> Nodes {
        let s = self.shapes.get(id);
        let mut out = FxHashSet::default();
        let named = self.changes.of(sh::SHAPE).iter();
        add(
            &mut out,
            named
                .filter(|(_, shape)| **shape == s.node)
                .map(|(n, _)| (*n).clone()),
        )?;
        for t in &s.targets {
            match t {
                Target::Node(_) => {}
                Target::Class(_) => self.add_retyped(&mut out)?,
                Target::SubjectsOf(p) => add(&mut out, self.changes.subjects(p.as_ref()))?,
                Target::ObjectsOf(p) => add(&mut out, self.changes.objects(p.as_ref()))?,
                Target::Sparql(i) => {
                    self.unread(&self.shapes.target_queries[*i as usize])?;
                }
                Target::Where(w) => {
                    self.add_conformance(*w, &mut out)?;
                    // Unless a constraint of the shape bounds them, every node of the graph
                    // may be a target: also one that the change brings in or takes out.
                    let empty = Graph::new();
                    let bounded = Validator::new(self.shapes, &empty).narrow_where(
                        *w,
                        &empty,
                        &mut Vec::new(),
                        0,
                    );
                    if !bounded {
                        for (s, o) in self.changes.by_predicate.values().flatten() {
                            add(&mut out, [(*s).clone(), (*o).clone()])?;
                        }
                    }
                }
            }
        }
        Some(out)
    }

    fn add_conformance(&mut self, id: ShapeId, out: &mut FxHashSet<Term>) -> Option<()> {
        let nodes = self.conformance(id);
        add(out, nodes.as_ref().as_ref()?.iter().cloned())
    }

    /// The nodes whose conformance to a shape may differ.
    fn conformance(&mut self, id: ShapeId) -> Rc<Nodes> {
        if let Some(nodes) = self.known.get(&id) {
            return Rc::clone(nodes);
        }
        if !self.active.insert(id) {
            let nodes = self.new.get(&id).map(Rc::clone);
            return nodes.unwrap_or_else(|| Rc::new(Some(FxHashSet::default())));
        }
        let s = self.shapes.get(id);
        let nodes = Rc::new(if s.deactivated {
            Some(FxHashSet::default())
        } else {
            self.constraints(s)
        });
        self.active.remove(&id);
        self.known.insert(id, Rc::clone(&nodes));
        nodes
    }

    fn constraints(&mut self, s: &Shape) -> Nodes {
        // The focus nodes a changed triple gives directly, and the value nodes that are walked
        // back to theirs.
        let mut foci = FxHashSet::default();
        let mut values = FxHashSet::default();
        if let Some(p) = &s.path {
            foci = self.changed(p, true)?;
        }
        for c in &s.components {
            match c {
                Component::Class(_) => self.add_retyped(&mut values)?,
                Component::RootClass(_) => self.same_classes()?,
                Component::Equals(p)
                | Component::Disjoint(p)
                | Component::LessThan(p)
                | Component::LessThanOrEquals(p)
                | Component::SubsetOf(p) => add(&mut foci, self.changed(p, true)?)?,
                Component::Closed { allowed, by_types } => {
                    for (p, changes) in &self.changes.by_predicate {
                        let typed = by_types.is_some() && *p == rdf::TYPE;
                        if typed || !allowed.contains(p) {
                            add(&mut values, changes.iter().map(|(s, _)| (*s).clone()))?;
                        }
                    }
                }
                Component::Not(x)
                | Component::Node(x)
                | Component::Property(x)
                | Component::SomeValue(x) => self.add_conformance(*x, &mut values)?,
                Component::And(xs) | Component::Or(xs) | Component::Xone(xs) => {
                    for x in xs {
                        self.add_conformance(*x, &mut values)?;
                    }
                }
                Component::Qualified {
                    shape, siblings, ..
                } => {
                    for x in std::iter::once(shape).chain(siblings) {
                        self.add_conformance(*x, &mut values)?;
                    }
                }
                Component::Sparql(k) => {
                    self.unread(&self.shapes.checks[*k as usize].query)?;
                }
                Component::MinListLength(_)
                | Component::MaxListLength(_)
                | Component::UniqueMembers => add(&mut values, self.lists(None)?)?,
                Component::MemberShape(x) => {
                    let members = self.conformance(*x);
                    add(&mut values, self.lists(Some(members.as_ref().as_ref()?))?)?;
                }
                Component::UniqueValuesFor { shape, properties } => {
                    add(&mut values, self.same_values(*shape, properties)?)?;
                }
                Component::ReifierShape { shape, path, .. } => {
                    let reifiers = self.conformance(*shape);
                    self.add_reified(path, reifiers.as_ref().as_ref()?, &mut foci)?;
                }
                // They read the value nodes only.
                Component::MinCount(_)
                | Component::MaxCount(_)
                | Component::HasValue(_)
                | Component::In(_)
                | Component::NodeKind(_)
                | Component::Datatype(_)
                | Component::MinExclusive(_)
                | Component::MinInclusive(_)
                | Component::MaxExclusive(_)
                | Component::MaxInclusive(_)
                | Component::MinLength(_)
                | Component::MaxLength(_)
                | Component::Pattern(_)
                | Component::LanguageIn(_)
                | Component::UniqueLang
                | Component::SingleLine => {}
            }
        }
        // `sh:values` and `sh:defaultValue` are value nodes of any focus node.
        let constants = s.values.iter().chain(&s.default_value);
        if constants.into_iter().any(|v| values.contains(v)) {
            return None;
        }
        match &s.path {
            Some(p) => add(&mut foci, self.reach(p, values, false)?)?,
            None => add(&mut foci, values)?,
        }
        Some(foci)
    }

    /// `None` when the class hierarchy changed: any instance may have changed class.
    fn same_classes(&self) -> Option<()> {
        self.changes.of(rdfs::SUB_CLASS_OF).is_empty().then_some(())
    }

    fn add_retyped(&self, out: &mut FxHashSet<Term>) -> Option<()> {
        self.same_classes()?;
        add(out, self.changes.subjects(rdf::TYPE))
    }

    /// `None` when the change touches what a query reads: any node may have other solutions.
    fn unread(&self, q: &ShapeQuery) -> Option<()> {
        let reads = query_reads(self.shapes, &q.query)?;
        (!meets(&self.changes.keys, &reads)).then_some(())
    }

    /// The lists that changed, or that have one of `members`: every node of them, as each is
    /// the head of a list too.
    fn lists(&self, members: Option<&FxHashSet<Term>>) -> Nodes {
        let mut nodes = FxHashSet::default();
        add(&mut nodes, self.changes.subjects(rdf::FIRST))?;
        add(&mut nodes, self.changes.subjects(rdf::REST))?;
        if let Some(members) = members {
            self.step(rdf::FIRST, members, false, &mut nodes)?;
        }
        let rest = Path::Predicate(rdf::REST.into_owned());
        self.reach(&Path::ZeroOrMore(Box::new(rest)), nodes, false)
    }

    /// The nodes that share a value of `properties` with a node whose values changed, or that
    /// became or stopped being a target of `shape` (`sh:uniqueValuesFor` compares each with
    /// all targets).
    fn same_values(&mut self, shape: ShapeId, properties: &[NamedNode]) -> Nodes {
        let mut nodes = self.targets(shape)?;
        for p in properties {
            add(&mut nodes, self.changes.subjects(p.as_ref()))?;
        }
        let mut out = nodes.clone();
        for g in self.graphs {
            for n in &nodes {
                // Nodes with the same values of every property share those of the first one
                // that has any.
                let mut found = Vec::new();
                for p in properties {
                    g.objects(n, p.as_ref(), &mut found);
                    if let Some(value) = found.drain(..).min_by_key(Term::to_string) {
                        let value = FxHashSet::from_iter([value]);
                        self.step(p.as_ref(), &value, false, &mut out)?;
                        break;
                    }
                }
            }
        }
        Some(out)
    }

    /// Adds the focus nodes of the triples of `path` that gained or lost a reifier, or have one
    /// of `reifiers`.
    fn add_reified(
        &self,
        path: &Path,
        reifiers: &FxHashSet<Term>,
        out: &mut FxHashSet<Term>,
    ) -> Option<()> {
        let mut triples: FxHashSet<Term> = self.changes.objects(rdf::REIFIES).collect();
        self.step(rdf::REIFIES, reifiers, true, &mut triples)?;
        let (predicate, inverse) = match path {
            Path::Predicate(p) => (p, false),
            Path::Inverse(inner) => match inner.as_ref() {
                Path::Predicate(p) => (p, true),
                _ => return Some(()),
            },
            _ => return Some(()),
        };
        add(
            out,
            triples.into_iter().filter_map(|t| match t {
                Term::Triple(t) if t.predicate == *predicate => Some(if inverse {
                    t.object.clone()
                } else {
                    t.subject.clone().into()
                }),
                _ => None,
            }),
        )
    }

    /// The nodes from which `path`, followed forwards or against its direction, may reach other
    /// nodes than before.
    fn changed(&self, path: &Path, forward: bool) -> Nodes {
        let mut out = FxHashSet::default();
        match path {
            Path::Predicate(p) if forward => add(&mut out, self.changes.subjects(p.as_ref()))?,
            Path::Predicate(p) => add(&mut out, self.changes.objects(p.as_ref()))?,
            Path::Inverse(p) => return self.changed(p, !forward),
            Path::Sequence(list) => {
                // From the last step to the first: the nodes where a later step changed, walked
                // back over this one, and those where this one changed.
                for step in in_order(list, !forward) {
                    out = self.reach(step, out, !forward)?;
                    add(&mut out, self.changed(step, forward)?)?;
                }
            }
            Path::Alternative(list) => {
                for p in list {
                    add(&mut out, self.changed(p, forward)?)?;
                }
            }
            Path::ZeroOrOne(p) => return self.changed(p, forward),
            Path::ZeroOrMore(p) | Path::OneOrMore(p) => {
                return self.repeat(p, self.changed(p, forward)?, !forward);
            }
        }
        Some(out)
    }

    /// The nodes that `path` reaches from `from`, before or after the change.
    fn reach(&self, path: &Path, from: FxHashSet<Term>, forward: bool) -> Nodes {
        let mut out = FxHashSet::default();
        if from.is_empty() {
            return Some(out);
        }
        match path {
            Path::Predicate(p) => self.step(p.as_ref(), &from, forward, &mut out)?,
            Path::Inverse(p) => return self.reach(p, from, !forward),
            Path::Sequence(list) => {
                out = from;
                for step in in_order(list, forward) {
                    out = self.reach(step, out, forward)?;
                }
            }
            Path::Alternative(list) => {
                for p in list {
                    add(&mut out, self.reach(p, from.clone(), forward)?)?;
                }
            }
            Path::ZeroOrOne(p) => {
                out = self.reach(p, from.clone(), forward)?;
                add(&mut out, from)?;
            }
            Path::ZeroOrMore(p) => return self.repeat(p, from, forward),
            Path::OneOrMore(p) => {
                return self.repeat(p, self.reach(p, from, forward)?, forward);
            }
        }
        Some(out)
    }

    /// `from`, and what `path` reaches from it in any number of steps.
    fn repeat(&self, path: &Path, from: FxHashSet<Term>, forward: bool) -> Nodes {
        let mut out = from.clone();
        let mut frontier = from;
        while !frontier.is_empty() {
            let next = self.reach(path, frontier, forward)?;
            frontier = next.into_iter().filter(|n| !out.contains(n)).collect();
            add(&mut out, frontier.iter().cloned())?;
        }
        Some(out)
    }

    /// Adds the objects of `p` of the nodes `from`, or its subjects when `!forward`.
    fn step(
        &self,
        p: NamedNodeRef<'_>,
        from: &FxHashSet<Term>,
        forward: bool,
        out: &mut FxHashSet<Term>,
    ) -> Option<()> {
        for g in self.graphs {
            // By ids where the graph has them: a node with too many neighbours is then given
            // up before their terms are read.
            if let Some(ids) = g.ids() {
                let Some(p) = ids.id_of(p.into()) else {
                    continue;
                };
                let mut found = Vec::new();
                for n in from.iter().filter_map(|n| ids.id_of(n.as_ref())) {
                    if forward {
                        ids.object_ids(n, p, &mut found);
                    } else {
                        ids.subject_ids(p, n, &mut found);
                    }
                    found.sort_unstable();
                    found.dedup();
                    if found.len() > MAX_FOCUS_NODES {
                        return None;
                    }
                    add(out, found.drain(..).filter_map(|id| ids.term_of(id)))?;
                }
                continue;
            }
            let mut found = Vec::new();
            for n in from {
                if forward {
                    g.objects(n, p, &mut found);
                } else {
                    g.subjects(p, n, &mut found);
                }
                add(out, found.drain(..))?;
            }
        }
        Some(())
    }
}

/// The steps of a sequence path, from the first or from the last.
fn in_order(list: &[Path], forward: bool) -> impl Iterator<Item = &Path> {
    let last = list.len().wrapping_sub(1);
    (0..list.len()).filter_map(move |i| list.get(if forward { i } else { last - i }))
}
