//! Which edges of a network a write touches (#1732).
//!
//! An edge query is read as triple patterns that hang together by their variables, down to
//! `?id`. A quad that a write added or removed can change an edge's rows only where it matches
//! one of the patterns; from there the patterns between it and `?id` lead to the edges, on the
//! data after the write. Too many edges are harmless (their rows are evaluated again and come
//! out the same), one too few would leave a wrong cost, so whatever is not understood here
//! means a build of the whole network.
//!
//! The data before the write is not needed: when a row used several quads that are gone, the
//! one nearest `?id` has only quads that are still there between itself and `?id`. For that,
//! each pattern has one next pattern, strictly nearer to `?id`, which holds wherever the
//! pattern itself matters: one of its own group, or, for one in an `OPTIONAL`, `MINUS` or
//! `EXISTS`, one of what that is applied to. A pattern joined later doesn't count: when
//! `{ A OPTIONAL { B } } C` finds a first `B`, the rows of `C` that it does not fit go.

use oxigraph::model::{NamedNode, NamedNodeRef, Term, Variable};
use oxigraph::sparql::{QueryDataset, QueryResults, SparqlEvaluator};
use spargebra::algebra::{
    Expression, Function, GraphPattern, OrderExpression, PropertyPathExpression,
};
use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern};
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use tripletrail_routing::FxSet;
use tripletrail_store::{Dataset, IdRows, Snapshot, TermId, register_table};

/// A triple pattern of the edge query, or a choice of predicates between two terms.
#[derive(Debug)]
struct Atom {
    /// The group it stands in, in [`Plan::groups`].
    group: usize,
    subject: TermPattern,
    object: TermPattern,
    /// The predicates it reads: one, or those of `a|b`, with whether each is `^` reversed.
    predicates: Vec<(NamedNode, bool)>,
    /// The graph it is read from, when inside `GRAPH`: a variable one stands for any.
    graph: Option<NamedNodePattern>,
    /// The next atom towards `?id`, once known; atoms with `?id` have none.
    next: Option<usize>,
    /// How many atoms lie between it and `?id`; `None` when none lead there.
    depth: Option<usize>,
}

impl Atom {
    fn variables(&self) -> impl Iterator<Item = &Variable> {
        [&self.subject, &self.object]
            .into_iter()
            .filter_map(variable)
    }

    fn pattern(&self) -> GraphPattern {
        let path = |(p, reversed): &(NamedNode, bool)| {
            let p = PropertyPathExpression::NamedNode(p.clone());
            if *reversed {
                PropertyPathExpression::Reverse(Box::new(p))
            } else {
                p
            }
        };
        let inner = match self.predicates.as_slice() {
            [(p, false)] => GraphPattern::Bgp {
                patterns: vec![TriplePattern {
                    subject: self.subject.clone(),
                    predicate: p.clone().into(),
                    object: self.object.clone(),
                }],
            },
            many => {
                let mut paths = many.iter().map(path);
                let first = paths
                    .next()
                    .unwrap_or(PropertyPathExpression::NegatedPropertySet(Vec::new()));
                GraphPattern::Path {
                    subject: self.subject.clone(),
                    path: paths.fold(first, |a, b| {
                        PropertyPathExpression::Alternative(Box::new(a), Box::new(b))
                    }),
                    object: self.object.clone(),
                }
            }
        };
        match &self.graph {
            Some(name) => GraphPattern::Graph {
                name: name.clone(),
                inner: Box::new(inner),
            },
            None => inner,
        }
    }
}

/// Where a group of patterns stands.
#[derive(Debug)]
enum Place {
    /// It is the query's own.
    Whole,
    /// A side of a `UNION` in a group: it holds together with the rest of that.
    Union(usize),
    /// The right side of an `OPTIONAL` or `MINUS`, or an `EXISTS`, in a group: applied to the
    /// solutions of these atoms of it (those of other groups among them aside).
    Applied(usize, Range<usize>),
}

/// A group of patterns that hold together.
#[derive(Debug)]
struct Group {
    place: Place,
    /// The variables that `BIND(?x AS ?y)` makes the same, `(y, x)`.
    same: Vec<(Variable, Variable)>,
}

#[derive(Debug)]
/// How the changes of an edge query's data lead to its edges.
pub(crate) struct Plan {
    atoms: Vec<Atom>,
    groups: Vec<Group>,
    id: Variable,
    /// Graph variables made so far: each `GRAPH ?g` is read as any graph.
    graphs: usize,
}

/// The variable of a pattern's subject or object; a blank node of the query is one too.
fn variable(t: &TermPattern) -> Option<&Variable> {
    match t {
        TermPattern::Variable(v) => Some(v),
        _ => None,
    }
}

/// `t` with a blank node of the query as the variable it is.
fn plain(t: &TermPattern) -> Option<TermPattern> {
    match t {
        TermPattern::BlankNode(b) => {
            Some(Variable::new_unchecked(format!("tt_blank_{}", b.as_str())).into())
        }
        TermPattern::Variable(_) | TermPattern::NamedNode(_) | TermPattern::Literal(_) => {
            Some(t.clone())
        }
        #[allow(unreachable_patterns, reason = "triple terms, with the rdf-12 feature")]
        _ => None,
    }
}

impl Plan {
    /// The plan of one branch of an edge query, whose id column is `id`. `None` when its edges
    /// can't be followed: a grouping, a limit, a sub-select, a path of any length, `SERVICE`, a
    /// predicate variable, a function that gives another value per call, or an id that no
    /// triple pattern binds.
    pub(crate) fn new(pattern: &GraphPattern, id: &Variable) -> Option<Self> {
        let mut plan = Self {
            atoms: Vec::new(),
            groups: vec![Group {
                place: Place::Whole,
                same: Vec::new(),
            }],
            id: id.clone(),
            graphs: 0,
        };
        let inner = rows_of(pattern)?;
        if !binds(inner, id) {
            return None;
        }
        plan.read(inner, 0, None)?;
        plan.connect();
        Some(plan)
    }

    fn group(&mut self, place: Place) -> usize {
        self.groups.push(Group {
            place,
            same: Vec::new(),
        });
        self.groups.len() - 1
    }

    fn read(
        &mut self,
        p: &GraphPattern,
        group: usize,
        graph: Option<&NamedNodePattern>,
    ) -> Option<()> {
        match p {
            GraphPattern::Bgp { patterns } => {
                for t in patterns {
                    let NamedNodePattern::NamedNode(p) = &t.predicate else {
                        return None;
                    };
                    self.atom(
                        &t.subject,
                        vec![(p.clone(), false)],
                        &t.object,
                        group,
                        graph,
                    )?;
                }
            }
            GraphPattern::Path {
                subject,
                path,
                object,
            } => self.path(subject, path, object, group, graph)?,
            GraphPattern::Join { left, right } | GraphPattern::Lateral { left, right } => {
                self.read(left, group, graph)?;
                self.read(right, group, graph)?;
            }
            GraphPattern::Union { left, right } => {
                for side in [left, right] {
                    let side_group = self.group(Place::Union(group));
                    self.read(side, side_group, graph)?;
                }
            }
            GraphPattern::LeftJoin {
                left,
                right,
                expression,
            } => {
                let start = self.atoms.len();
                self.read(left, group, graph)?;
                let side = self.group(Place::Applied(group, start..self.atoms.len()));
                let start = self.atoms.len();
                self.read(right, side, graph)?;
                if let Some(e) = expression {
                    self.expression(e, side, start, graph)?;
                }
            }
            GraphPattern::Minus { left, right } => {
                let start = self.atoms.len();
                self.read(left, group, graph)?;
                let side = self.group(Place::Applied(group, start..self.atoms.len()));
                self.read(right, side, graph)?;
            }
            GraphPattern::Filter { expr, inner } => {
                let start = self.atoms.len();
                self.read(inner, group, graph)?;
                self.expression(expr, group, start, graph)?;
            }
            GraphPattern::Extend {
                inner,
                variable,
                expression,
            } => {
                let start = self.atoms.len();
                self.read(inner, group, graph)?;
                if let Expression::Variable(x) = expression {
                    self.groups[group].same.push((variable.clone(), x.clone()));
                }
                self.expression(expression, group, start, graph)?;
            }
            GraphPattern::Graph { name, inner } => {
                let name = match name {
                    NamedNodePattern::NamedNode(_) => name.clone(),
                    NamedNodePattern::Variable(_) => {
                        self.graphs += 1;
                        Variable::new_unchecked(format!("tt_graph_{}", self.graphs)).into()
                    }
                };
                self.read(inner, group, Some(&name))?;
            }
            GraphPattern::Values { .. } => {}
            GraphPattern::OrderBy { .. }
            | GraphPattern::Project { .. }
            | GraphPattern::Distinct { .. }
            | GraphPattern::Reduced { .. }
            | GraphPattern::Slice { .. }
            | GraphPattern::Group { .. }
            | GraphPattern::Service { .. } => return None,
        }
        Some(())
    }

    fn atom(
        &mut self,
        subject: &TermPattern,
        predicates: Vec<(NamedNode, bool)>,
        object: &TermPattern,
        group: usize,
        graph: Option<&NamedNodePattern>,
    ) -> Option<()> {
        // The columns of a table that the query's rewrite made hold no triples of the store.
        if predicates
            .iter()
            .any(|(p, _)| tripletrail_store::is_table_column(p.as_str()))
        {
            return None;
        }
        self.atoms.push(Atom {
            group,
            subject: plain(subject)?,
            object: plain(object)?,
            predicates,
            graph: graph.cloned(),
            next: None,
            depth: None,
        });
        Some(())
    }

    fn path(
        &mut self,
        subject: &TermPattern,
        path: &PropertyPathExpression,
        object: &TermPattern,
        group: usize,
        graph: Option<&NamedNodePattern>,
    ) -> Option<()> {
        match path {
            PropertyPathExpression::Sequence(a, b) => {
                self.graphs += 1;
                let between = TermPattern::from(Variable::new_unchecked(format!(
                    "tt_between_{}",
                    self.graphs
                )));
                self.path(subject, a, &between, group, graph)?;
                self.path(&between, b, object, group, graph)
            }
            PropertyPathExpression::Reverse(p)
                if !matches!(**p, PropertyPathExpression::Alternative(..)) =>
            {
                self.path(object, p, subject, group, graph)
            }
            _ => {
                let mut predicates = Vec::new();
                choices(path, false, &mut predicates)?;
                self.atom(subject, predicates, object, group, graph)
            }
        }
    }

    /// The patterns of the `EXISTS` in an expression, which is applied to the
    /// solutions of the atoms of `group` from `start` on.
    fn expression(
        &mut self,
        e: &Expression,
        group: usize,
        start: usize,
        graph: Option<&NamedNodePattern>,
    ) -> Option<()> {
        match e {
            Expression::NamedNode(_)
            | Expression::Literal(_)
            | Expression::Variable(_)
            | Expression::Bound(_) => Some(()),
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
            | Expression::Divide(a, b) => {
                self.expression(a, group, start, graph)?;
                self.expression(b, group, start, graph)
            }
            Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
                self.expression(a, group, start, graph)
            }
            Expression::In(a, list) => {
                self.expression(a, group, start, graph)?;
                list.iter()
                    .try_for_each(|e| self.expression(e, group, start, graph))
            }
            Expression::If(a, b, c) => [a, b, c]
                .into_iter()
                .try_for_each(|e| self.expression(e, group, start, graph)),
            Expression::Coalesce(list) => list
                .iter()
                .try_for_each(|e| self.expression(e, group, start, graph)),
            Expression::FunctionCall(f, list) => {
                if matches!(
                    f,
                    Function::Rand
                        | Function::Now
                        | Function::Uuid
                        | Function::StrUuid
                        | Function::BNode
                ) {
                    return None;
                }
                list.iter()
                    .try_for_each(|e| self.expression(e, group, start, graph))
            }
            Expression::Exists(p) => {
                let side = self.group(Place::Applied(group, start..self.atoms.len()));
                self.read(p, side, graph)
            }
        }
    }

    /// The variables that are the edge's id in `group`: none in one applied to another, whose
    /// atoms count only for the edges that the other has found.
    fn ids(&self, group: usize) -> HashSet<&Variable> {
        let mut ids = match self.groups[group].place {
            Place::Whole => HashSet::from([&self.id]),
            Place::Union(around) => self.ids(around),
            Place::Applied(..) => return HashSet::new(),
        };
        // A chain of BINDs, in either order.
        for _ in 0..self.groups[group].same.len() {
            for (y, x) in &self.groups[group].same {
                if ids.contains(y) {
                    ids.insert(x);
                }
            }
        }
        ids
    }

    /// Whether atom `j` holds wherever an atom of `group` matters.
    fn holds(&self, group: usize, j: usize) -> bool {
        self.atoms[j].group == group
            || match &self.groups[group].place {
                Place::Whole => false,
                Place::Union(around) => self.holds(*around, j),
                Place::Applied(to, atoms) => self.atoms[j].group == *to && atoms.contains(&j),
            }
    }

    /// Finds each atom's next one towards `?id`.
    fn connect(&mut self) {
        for i in 0..self.atoms.len() {
            let ids = self.ids(self.atoms[i].group);
            if self.atoms[i].variables().any(|v| ids.contains(v)) {
                self.atoms[i].depth = Some(0);
            }
        }
        for depth in 1..=self.atoms.len() {
            let found: Vec<(usize, usize)> = (0..self.atoms.len())
                .filter(|&i| self.atoms[i].depth.is_none())
                .filter_map(|i| {
                    let next = (0..self.atoms.len()).find(|&j| {
                        self.atoms[j].depth == Some(depth - 1)
                            && self.holds(self.atoms[i].group, j)
                            && self.atoms[i]
                                .variables()
                                .any(|v| self.atoms[j].variables().any(|w| v == w))
                    })?;
                    Some((i, next))
                })
                .collect();
            if found.is_empty() {
                break;
            }
            for (i, next) in found {
                self.atoms[i].depth = Some(depth);
                self.atoms[i].next = Some(next);
            }
        }
    }

    /// The predicates whose quads can change an edge.
    pub(crate) fn predicates(&self) -> impl Iterator<Item = NamedNodeRef<'_>> {
        self.atoms
            .iter()
            .flat_map(|a| a.predicates.iter().map(|(p, _)| p.as_ref()))
    }

    /// Adds to `out` the ids of the edges whose rows `changed` (subject, predicate and object
    /// ids of quads added or removed before `view` was taken) can have changed. `None` when
    /// that is not known, or there are more than `limit`.
    #[allow(clippy::too_many_arguments, reason = "the parts of one evaluation")]
    pub(crate) fn edges(
        &self,
        store: &Dataset,
        view: &Snapshot,
        dataset: Option<&QueryDataset>,
        evaluator: &dyn Fn() -> SparqlEvaluator,
        changed: &[[u64; 3]],
        limit: usize,
        out: &mut FxSet<Term>,
    ) -> Option<()> {
        for atom in &self.atoms {
            let ids = self.ids(atom.group);
            let mut columns: Vec<&Variable> = Vec::new();
            for v in atom.variables() {
                if !columns.contains(&v) {
                    columns.push(v);
                }
            }
            let mut rows: BTreeSet<Vec<u64>> = BTreeSet::new();
            for (p, reversed) in &atom.predicates {
                // A term the store does not know is in no changed quad.
                let Some(p) = view.term_id(p.as_ref().into()) else {
                    continue;
                };
                for &[s, _, o] in changed.iter().filter(|c| c[1] == p.0) {
                    let ends = if *reversed { [o, s] } else { [s, o] };
                    if let Some(row) = matched(view, atom, &columns, ends) {
                        rows.insert(row);
                    }
                }
            }
            if rows.is_empty() {
                continue;
            }
            // Nothing leads from it to an edge: it can matter to every one.
            atom.depth?;
            if let Some(c) = columns.iter().position(|v| ids.contains(v)) {
                for row in &rows {
                    out.insert(view.term(TermId(row[c])).ok()?);
                }
            } else {
                self.follow(
                    atom, &columns, rows, store, view, dataset, evaluator, limit, out,
                )?;
            }
            if out.len() > limit {
                return None;
            }
        }
        Some(())
    }

    /// The ids at the end of the way from `atom`, whose `columns` have the values `rows`.
    #[allow(clippy::too_many_arguments, reason = "the parts of one evaluation")]
    fn follow(
        &self,
        atom: &Atom,
        columns: &[&Variable],
        rows: BTreeSet<Vec<u64>>,
        store: &Dataset,
        view: &Snapshot,
        dataset: Option<&QueryDataset>,
        evaluator: &dyn Fn() -> SparqlEvaluator,
        limit: usize,
        out: &mut FxSet<Term>,
    ) -> Option<()> {
        let ids = IdRows {
            width: columns.len(),
            ids: rows.into_iter().flatten().map(TermId).collect(),
        };
        let mut pattern = table_pattern(columns.iter().copied(), ids)?;
        let mut at = atom;
        while let Some(next) = at.next {
            at = &self.atoms[next];
            pattern = GraphPattern::Join {
                left: Box::new(pattern),
                right: Box::new(at.pattern()),
            };
        }
        let named = self.ids(at.group);
        let id = at.variables().find(|v| named.contains(v))?.clone();
        let query = spargebra::Query::Select {
            dataset: None,
            pattern: GraphPattern::Distinct {
                inner: Box::new(GraphPattern::Project {
                    inner: Box::new(pattern),
                    variables: vec![id],
                }),
            },
            base_iri: None,
        };
        for solution in solutions(store, view, dataset, evaluator(), query)? {
            if let Some(id) = solution.ok()?.get(0) {
                out.insert(id.clone());
            }
            if out.len() > limit {
                return None;
            }
        }
        Some(())
    }
}

/// The values that a changed quad with the ends `ends` gives the variables `columns` of `atom`,
/// if it matches. A literal of the pattern counts as matching: the store may keep it under
/// another writing.
fn matched(
    view: &Snapshot,
    atom: &Atom,
    columns: &[&Variable],
    ends: [u64; 2],
) -> Option<Vec<u64>> {
    let mut row = vec![0; columns.len()];
    for (t, end) in [&atom.subject, &atom.object].into_iter().zip(ends) {
        match t {
            TermPattern::Variable(v) => {
                let c = columns.iter().position(|w| *w == v)?;
                if row[c] != 0 && row[c] != end {
                    return None;
                }
                row[c] = end;
            }
            TermPattern::NamedNode(n)
                if view.term_id(n.as_ref().into()).map(|i| i.0) != Some(end) =>
            {
                return None;
            }
            _ => {}
        }
    }
    Some(row)
}

/// The predicates of `a|b|^c`; `None` for any other path.
fn choices(
    p: &PropertyPathExpression,
    reversed: bool,
    out: &mut Vec<(NamedNode, bool)>,
) -> Option<()> {
    match p {
        PropertyPathExpression::NamedNode(n) => {
            out.push((n.clone(), reversed));
            Some(())
        }
        PropertyPathExpression::Reverse(p) => choices(p, !reversed, out),
        PropertyPathExpression::Alternative(a, b) => {
            choices(a, reversed, out)?;
            choices(b, reversed, out)
        }
        _ => None,
    }
}

/// What a `SELECT` projects, without the clauses that leave each row as it is.
fn rows_of(p: &GraphPattern) -> Option<&GraphPattern> {
    match p {
        GraphPattern::Distinct { inner } | GraphPattern::Reduced { inner } => rows_of(inner),
        GraphPattern::Project { inner, .. } => Some(unordered(inner)),
        _ => None,
    }
}

/// `p` without an `ORDER BY` by variables: the order of a network's rows says nothing.
fn unordered(p: &GraphPattern) -> &GraphPattern {
    match p {
        GraphPattern::OrderBy { inner, expression }
            if expression.iter().all(|e| {
                let (OrderExpression::Asc(e) | OrderExpression::Desc(e)) = e;
                matches!(e, Expression::Variable(_))
            }) =>
        {
            unordered(inner)
        }
        p => p,
    }
}

/// Whether a triple pattern binds `v` in every solution of `p`.
fn binds(p: &GraphPattern, v: &Variable) -> bool {
    let is = |t: &TermPattern| variable(t) == Some(v);
    match p {
        GraphPattern::Bgp { patterns } => patterns.iter().any(|t| is(&t.subject) || is(&t.object)),
        GraphPattern::Path {
            subject, object, ..
        } => is(subject) || is(object),
        GraphPattern::Join { left, right } | GraphPattern::Lateral { left, right } => {
            binds(left, v) || binds(right, v)
        }
        GraphPattern::Union { left, right } => binds(left, v) && binds(right, v),
        GraphPattern::LeftJoin { left, .. } | GraphPattern::Minus { left, .. } => binds(left, v),
        GraphPattern::Extend {
            inner,
            variable,
            expression: Expression::Variable(x),
        } if variable == v => binds(inner, x),
        GraphPattern::Filter { inner, .. }
        | GraphPattern::Extend { inner, .. }
        | GraphPattern::Graph { inner, .. } => binds(inner, v),
        _ => false,
    }
}

/// The edge query `p` for the edges whose ids `table` gives, asked with the variable that a
/// triple pattern binds to the id: next to that pattern, where the evaluator can start.
pub(crate) fn limited(
    p: &GraphPattern,
    id: &Variable,
    table: &dyn Fn(&Variable) -> Option<GraphPattern>,
) -> Option<GraphPattern> {
    let join = |v: &Variable| {
        Some(GraphPattern::Join {
            left: Box::new(table(v)?),
            right: Box::new(p.clone()),
        })
    };
    let boxed = |p: &GraphPattern, v: &Variable| limited(p, v, table).map(Box::new);
    Some(match p {
        GraphPattern::Distinct { inner } => GraphPattern::Distinct {
            inner: boxed(inner, id)?,
        },
        GraphPattern::Reduced { inner } => GraphPattern::Reduced {
            inner: boxed(inner, id)?,
        },
        GraphPattern::Project { inner, variables } => GraphPattern::Project {
            inner: boxed(inner, id)?,
            variables: variables.clone(),
        },
        GraphPattern::OrderBy { inner, expression } => GraphPattern::OrderBy {
            inner: boxed(inner, id)?,
            expression: expression.clone(),
        },
        GraphPattern::Filter { expr, inner } => GraphPattern::Filter {
            expr: expr.clone(),
            inner: boxed(inner, id)?,
        },
        GraphPattern::Extend {
            inner,
            variable,
            expression,
        } => {
            let v = match expression {
                Expression::Variable(x) if variable == id => x,
                _ => id,
            };
            GraphPattern::Extend {
                inner: boxed(inner, v)?,
                variable: variable.clone(),
                expression: expression.clone(),
            }
        }
        GraphPattern::Union { left, right } => GraphPattern::Union {
            left: boxed(left, id)?,
            right: boxed(right, id)?,
        },
        GraphPattern::Minus { left, right } => GraphPattern::Minus {
            left: boxed(left, id)?,
            right: right.clone(),
        },
        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => GraphPattern::LeftJoin {
            left: boxed(left, id)?,
            right: right.clone(),
            expression: expression.clone(),
        },
        GraphPattern::Join { left, right } if binds(left, id) => GraphPattern::Join {
            left: boxed(left, id)?,
            right: right.clone(),
        },
        GraphPattern::Join { left, right } if binds(right, id) => GraphPattern::Join {
            left: left.clone(),
            right: boxed(right, id)?,
        },
        GraphPattern::Lateral { left, right } if binds(left, id) => GraphPattern::Lateral {
            left: boxed(left, id)?,
            right: right.clone(),
        },
        _ => join(id)?,
    })
}

/// A pattern that gives `variables` the rows of `ids`, from a table of this query's.
pub(crate) fn table_pattern<'a>(
    variables: impl IntoIterator<Item = &'a Variable>,
    ids: IdRows,
) -> Option<GraphPattern> {
    let row = Variable::new_unchecked("tt_row");
    let patterns = variables
        .into_iter()
        .zip(register_table(ids)?)
        .map(|(v, column)| TriplePattern {
            subject: row.clone().into(),
            predicate: column.into(),
            object: v.clone().into(),
        })
        .collect();
    Some(GraphPattern::Bgp { patterns })
}

/// The solutions of a query on `view`; `None` for an error, which the build of the whole
/// network reports if it is one there too.
fn solutions(
    store: &Dataset,
    view: &Snapshot,
    dataset: Option<&QueryDataset>,
    evaluator: SparqlEvaluator,
    query: spargebra::Query,
) -> Option<oxigraph::sparql::QuerySolutionIter<'static>> {
    let mut prepared = evaluator.for_query(query);
    if let Some(d) = dataset {
        *prepared.dataset_mut() = d.clone();
    }
    match store.execute_on(prepared, Some(view.clone())).ok()? {
        QueryResults::Solutions(s) => Some(s),
        _ => None,
    }
}
