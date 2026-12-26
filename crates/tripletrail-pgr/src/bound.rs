//! Parameters given as variables bound around the call (#785): `pgr:start_vid ?s` where `?s`
//! takes its values from a `VALUES` block or a sub-select inside the SERVICE pattern, or from
//! the pattern before the SERVICE (the engine's bind join hands those over as a `VALUES`
//! block). The service runs once for all the values, every answer row binds the variable to
//! its own vertex, and the answers are joined with the rows of values: two variables bound
//! together are taken as pairs, not as every combination. Shared by the pgr and path
//! services.

use oxigraph::model::Term;
use oxigraph::sparql::{QuerySolution, Variable};
use spargebra::algebra::GraphPattern;
use spargebra::term::{GroundTerm, NamedNodePattern, TermPattern};
use std::collections::HashMap;
use std::sync::Arc;
use tripletrail_routing::cancel;

/// Most distinct values the engine hands over from the pattern before a SERVICE (its bind
/// join's limit); more are taken with a sub-select inside the SERVICE.
pub const MAX_VALUES: usize = 10_000;

/// Rows of values over some variables (`None`: unbound).
#[derive(Clone, Debug, Default)]
pub struct Table {
    pub variables: Vec<Variable>,
    pub rows: Vec<Vec<Option<Term>>>,
}

impl Table {
    /// The distinct values of `variable`, in the order they first come.
    pub fn values_of(&self, variable: &Variable) -> Vec<Term> {
        let Some(i) = self.variables.iter().position(|v| v == variable) else {
            return Vec::new();
        };
        let mut seen = std::collections::HashSet::new();
        self.rows
            .iter()
            .filter_map(|r| r[i].clone())
            .filter(|t| seen.insert(t.clone()))
            .collect()
    }

    /// The rows of both tables that agree on their common variables, merged.
    fn join(self, other: Table) -> Table {
        let mut variables = self.variables.clone();
        for v in &other.variables {
            if !variables.contains(v) {
                variables.push(v.clone());
            }
        }
        let place = |t: &Table, row: &[Option<Term>]| -> Vec<Option<Term>> {
            let mut out = vec![None; variables.len()];
            for (v, value) in t.variables.iter().zip(row) {
                if let Some(i) = variables.iter().position(|w| w == v) {
                    out[i].clone_from(value);
                }
            }
            out
        };
        let mut rows = Vec::new();
        for a in &self.rows {
            let a = place(&self, a);
            for b in &other.rows {
                let b = place(&other, b);
                if let Some(m) = merge(&a, &b) {
                    rows.push(m);
                }
            }
        }
        Table { variables, rows }
    }
}

/// `a` and `b` (over the same variables) merged, when they agree where both are bound.
fn merge(a: &[Option<Term>], b: &[Option<Term>]) -> Option<Vec<Option<Term>>> {
    a.iter()
        .zip(b)
        .map(|(x, y)| match (x, y) {
            (Some(x), Some(y)) if x != y => Err(()),
            (Some(x), _) => Ok(Some(x.clone())),
            (None, y) => Ok(y.clone()),
        })
        .collect::<Result<_, ()>>()
        .ok()
}

/// The rows of values as pairs of `start` and `end` (#785): each start once, in the order it
/// first comes, with its own ends, so that a search from it looks for those only and no answer
/// is made for a start and end that are no pair. `None` when a row leaves one of them unbound.
pub fn pairs(table: &Table, start: &Variable, end: &Variable) -> Option<Vec<(Term, Vec<Term>)>> {
    let i = table.variables.iter().position(|v| v == start)?;
    let j = table.variables.iter().position(|v| v == end)?;
    let mut out: Vec<(Term, Vec<Term>)> = Vec::new();
    let mut at: HashMap<Term, usize> = HashMap::new();
    for row in &table.rows {
        let (Some(s), Some(e)) = (&row[i], &row[j]) else {
            return None;
        };
        let n = *at.entry(s.clone()).or_insert_with(|| {
            out.push((s.clone(), Vec::new()));
            out.len() - 1
        });
        if !out[n].1.contains(e) {
            out[n].1.push(e.clone());
        }
    }
    Some(out)
}

/// The rows of values by the value of `variable`, in the order each first comes (#952); a
/// row that leaves it unbound goes with none.
pub fn groups(table: &Table, variable: &Variable) -> Vec<(Term, Table)> {
    let Some(i) = table.variables.iter().position(|v| v == variable) else {
        return Vec::new();
    };
    let mut out: Vec<(Term, Table)> = Vec::new();
    let mut at: HashMap<Term, usize> = HashMap::new();
    for row in &table.rows {
        let Some(value) = &row[i] else { continue };
        let n = *at.entry(value.clone()).or_insert_with(|| {
            out.push((
                value.clone(),
                Table {
                    variables: table.variables.clone(),
                    rows: Vec::new(),
                },
            ));
            out.len() - 1
        });
        out[n].1.rows.push(row.clone());
    }
    out
}

/// `pattern` with `variable` as the object of its triples replaced by `value`.
pub fn substitute(pattern: &GraphPattern, variable: &Variable, value: &Term) -> GraphPattern {
    match pattern {
        GraphPattern::Join { left, right } => GraphPattern::Join {
            left: Box::new(substitute(left, variable, value)),
            right: Box::new(substitute(right, variable, value)),
        },
        GraphPattern::Bgp { patterns } => GraphPattern::Bgp {
            patterns: patterns
                .iter()
                .map(|t| match &t.object {
                    TermPattern::Variable(v) if v == variable => {
                        let mut t = t.clone();
                        t.object = object(value.clone());
                        t
                    }
                    _ => t.clone(),
                })
                .collect(),
        },
        other => other.clone(),
    }
}

/// The rows of `table` without `variable`, as a `VALUES` block (each row once); `None` when
/// no other variable is left.
pub fn values_without(table: &Table, variable: &Variable) -> Option<GraphPattern> {
    let keep: Vec<usize> = (0..table.variables.len())
        .filter(|&i| table.variables[i] != *variable)
        .collect();
    if keep.is_empty() {
        return None;
    }
    let mut bindings: Vec<Vec<Option<GroundTerm>>> = Vec::new();
    for row in &table.rows {
        let r: Vec<Option<GroundTerm>> = keep
            .iter()
            .map(|&i| match &row[i] {
                Some(Term::NamedNode(n)) => Some(GroundTerm::NamedNode(n.clone())),
                Some(Term::Literal(l)) => Some(GroundTerm::Literal(l.clone())),
                _ => None,
            })
            .collect();
        if !bindings.contains(&r) {
            bindings.push(r);
        }
    }
    Some(GraphPattern::Values {
        variables: keep.iter().map(|&i| table.variables[i].clone()).collect(),
        bindings,
    })
}

/// What binds the parameter variables, taken out of a SERVICE pattern.
#[derive(Debug, Default)]
pub struct Bindings {
    /// `VALUES` blocks, as tables.
    pub values: Vec<Table>,
    /// Sub-selects that project a parameter variable, to be evaluated by the service.
    pub selects: Vec<GraphPattern>,
}

impl Bindings {
    /// Whether one of them binds `variable`.
    pub(crate) fn binds(&self, variable: &Variable) -> bool {
        self.values.iter().any(|t| t.variables.contains(variable))
            || self.selects.iter().any(|s| projected(s).contains(variable))
    }
}

/// The variables given as objects of `predicates` (full IRIs) in the triples of `pattern`
/// (not inside its sub-selects).
pub fn parameter_variables(pattern: &GraphPattern, predicates: &[&str]) -> Vec<Variable> {
    let mut out = Vec::new();
    walk(pattern, &mut |p| {
        if let GraphPattern::Bgp { patterns } = p {
            for t in patterns {
                if let (NamedNodePattern::NamedNode(n), TermPattern::Variable(v)) =
                    (&t.predicate, &t.object)
                    && predicates.contains(&n.as_str())
                    && !out.contains(v)
                {
                    out.push(v.clone());
                }
            }
        }
    });
    out
}

/// The `(predicate, variable)` triples of `pattern` whose predicate is one of `predicates`.
pub fn parameter_triples(
    pattern: &GraphPattern,
    predicates: &[&str],
) -> Vec<(oxigraph::model::NamedNode, Variable)> {
    let mut out = Vec::new();
    walk(pattern, &mut |p| {
        if let GraphPattern::Bgp { patterns } = p {
            for t in patterns {
                if let (NamedNodePattern::NamedNode(n), TermPattern::Variable(v)) =
                    (&t.predicate, &t.object)
                    && predicates.contains(&n.as_str())
                {
                    out.push((n.clone(), v.clone()));
                }
            }
        }
    });
    out
}

/// `[] predicate value`, as the services read their parameters (a fresh subject).
pub fn triple(
    predicate: &oxigraph::model::NamedNode,
    value: Term,
) -> spargebra::term::TriplePattern {
    spargebra::term::TriplePattern {
        subject: TermPattern::BlankNode(spargebra::term::BlankNode::default()),
        predicate: NamedNodePattern::NamedNode(predicate.clone()),
        object: object(value),
    }
}

/// A value as the object of a triple pattern.
fn object(value: Term) -> TermPattern {
    match value {
        Term::NamedNode(n) => TermPattern::NamedNode(n),
        Term::Literal(l) => TermPattern::Literal(l),
        Term::BlankNode(b) => TermPattern::BlankNode(b),
        #[allow(unreachable_patterns, reason = "with RDF 1.2, a term may be a triple")]
        _ => TermPattern::Variable(Variable::new_unchecked("unsupported")),
    }
}

/// Whether `pattern` gives one of `predicates` a constant (not a variable) in its triples.
pub fn has_constant(pattern: &GraphPattern, predicates: &[&str]) -> bool {
    let mut found = false;
    walk(pattern, &mut |p| {
        if let GraphPattern::Bgp { patterns } = p {
            found |= patterns.iter().any(|t| {
                matches!(&t.predicate, NamedNodePattern::NamedNode(n) if predicates.contains(&n.as_str()))
                    && !matches!(t.object, TermPattern::Variable(_))
            });
        }
    });
    found
}

/// Whether `pattern` asks for the `tt:` function `name` (not in a sub-select).
pub(crate) fn asks_for(pattern: &GraphPattern, name: &str) -> bool {
    let mut found = false;
    walk(pattern, &mut |p| {
        if let GraphPattern::Bgp { patterns } = p {
            found |= patterns.iter().any(|t| {
                matches!(&t.object, TermPattern::NamedNode(n) if n.as_str().strip_prefix(crate::TT) == Some(name))
            });
        }
    });
    found
}

fn walk(pattern: &GraphPattern, f: &mut impl FnMut(&GraphPattern)) {
    f(pattern);
    if let GraphPattern::Join { left, right } = pattern {
        walk(left, f);
        walk(right, f);
    }
}

/// `pattern` without the `VALUES` blocks and sub-selects that bind any of `parameters`, and
/// those. Only the parts joined at the top of the pattern are looked at, as the services read
/// them.
pub fn take(pattern: &GraphPattern, parameters: &[Variable]) -> (GraphPattern, Bindings) {
    let mut bindings = Bindings::default();
    let rest = strip(pattern, parameters, &mut bindings).unwrap_or_else(|| GraphPattern::Bgp {
        patterns: Vec::new(),
    });
    (rest, bindings)
}

fn strip(
    pattern: &GraphPattern,
    parameters: &[Variable],
    bindings: &mut Bindings,
) -> Option<GraphPattern> {
    if is_vehicle_values(pattern) {
        // Its ?vehicle is whose value a row is, not a value of the parameter (#942).
        return Some(pattern.clone());
    }
    match pattern {
        GraphPattern::Join { left, right } => {
            match (
                strip(left, parameters, bindings),
                strip(right, parameters, bindings),
            ) {
                (Some(l), Some(r)) => Some(GraphPattern::Join {
                    left: Box::new(l),
                    right: Box::new(r),
                }),
                (l, r) => l.or(r),
            }
        }
        GraphPattern::Values {
            variables,
            bindings: rows,
        } if variables.iter().any(|v| parameters.contains(v)) => {
            bindings.values.push(Table {
                variables: variables.clone(),
                rows: rows
                    .iter()
                    .map(|r| r.iter().map(|t| t.as_ref().and_then(ground)).collect())
                    .collect(),
            });
            None
        }
        GraphPattern::Project { variables, .. }
            if variables.iter().any(|v| parameters.contains(v)) =>
        {
            bindings.selects.push(pattern.clone());
            None
        }
        GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. }
        | GraphPattern::OrderBy { inner, .. }
            if projects_any(inner, parameters) =>
        {
            bindings.selects.push(pattern.clone());
            None
        }
        other => Some(other.clone()),
    }
}

fn projects_any(pattern: &GraphPattern, parameters: &[Variable]) -> bool {
    projected(pattern).iter().any(|v| parameters.contains(v))
}

/// The variables a sub-select or a `VALUES` block gives.
pub(crate) fn projected(pattern: &GraphPattern) -> &[Variable] {
    match pattern {
        GraphPattern::Project { variables, .. } | GraphPattern::Values { variables, .. } => {
            variables
        }
        GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. }
        | GraphPattern::OrderBy { inner, .. } => projected(inner),
        _ => &[],
    }
}

/// Whether `pattern` gives the values of vehicles (#942): a sub-select or `VALUES` block with
/// `?v_property` and `?v_value`.
pub(crate) fn is_vehicle_values(pattern: &GraphPattern) -> bool {
    let variables = projected(pattern);
    ["v_property", "v_value"]
        .iter()
        .all(|name| variables.iter().any(|v| v.as_str() == *name))
}

/// Whether `pattern` gives the compatibility rules to check (#1951): `?rule`, in a sub-select
/// or `VALUES` block that is none of a call's other tables.
pub(crate) fn is_rule_choice(pattern: &GraphPattern) -> bool {
    projected(pattern).iter().any(|v| v.as_str() == "rule")
}

/// Whether `pattern` gives the places to change vehicles (#947): `?h_node`, in a sub-select or
/// `VALUES` block.
pub(crate) fn is_handovers(pattern: &GraphPattern) -> bool {
    projected(pattern).iter().any(|v| v.as_str() == "h_node")
}

/// The part of `pattern` that gives the values of named vehicles, if any.
pub(crate) fn named_vehicles(pattern: &GraphPattern) -> Option<GraphPattern> {
    let mut found = None;
    walk(pattern, &mut |p| {
        if is_vehicle_values(p) && projected(p).iter().any(|v| v.as_str() == "vehicle") {
            found = Some(p.clone());
        }
    });
    found
}

fn ground(t: &GroundTerm) -> Option<Term> {
    match t {
        GroundTerm::NamedNode(n) => Some(n.clone().into()),
        GroundTerm::Literal(l) => Some(l.clone().into()),
        #[allow(unreachable_patterns, reason = "with RDF 1.2, GroundTerm has triples")]
        _ => None,
    }
}

/// One table from the `VALUES` blocks and the evaluated sub-selects (joined, as SPARQL joins
/// the parts of a pattern), with only the variables they bind.
pub fn table(tables: Vec<Table>) -> Table {
    tables.into_iter().reduce(Table::join).unwrap_or_default()
}

/// The answers of a service (`variables` and `rows`) joined with `table` on their common
/// variables: the answers bind the parameter variables to their own vertex, and only those
/// whose vertices come together in a row of values are kept, with that row's other values.
pub fn join(
    variables: &Arc<[Variable]>,
    rows: Vec<QuerySolution>,
    table: &Table,
) -> (Arc<[Variable]>, Vec<QuerySolution>) {
    let mut all: Vec<Variable> = variables.to_vec();
    for v in &table.variables {
        if !all.contains(v) {
            all.push(v.clone());
        }
    }
    let all: Arc<[Variable]> = all.into();
    // The rows of values by their values of the variables the answers bind too; rows with
    // one of those unbound join with every answer.
    let common: Vec<(usize, usize)> = table
        .variables
        .iter()
        .enumerate()
        .filter_map(|(i, v)| variables.iter().position(|w| w == v).map(|j| (i, j)))
        .collect();
    let mut by_key: HashMap<Vec<&Term>, Vec<usize>> = HashMap::new();
    let mut loose = Vec::new();
    for (n, row) in table.rows.iter().enumerate() {
        match common
            .iter()
            .map(|&(i, _)| row[i].as_ref())
            .collect::<Option<Vec<_>>>()
        {
            Some(key) => by_key.entry(key).or_default().push(n),
            None => loose.push(n),
        }
    }
    let mut out = Vec::new();
    for answer in rows {
        let values = answer.values();
        let key: Option<Vec<&Term>> = common.iter().map(|&(_, j)| values[j].as_ref()).collect();
        let matched = key.as_ref().and_then(|k| by_key.get(k));
        let candidates = matched
            .into_iter()
            .flatten()
            .chain(&loose)
            .copied()
            .collect::<Vec<_>>();
        // An answer that leaves a common variable unbound joins with every row.
        let candidates = if key.is_none() {
            (0..table.rows.len()).collect()
        } else {
            candidates
        };
        let mut base: Vec<Option<Term>> = values.to_vec();
        base.resize(all.len(), None);
        for (i, n) in candidates.into_iter().enumerate() {
            // The answer's own row is counted already; each further row of values repeats it.
            if i > 0 && !cancel::hold(size_of_val(base.as_slice()) + size_of::<QuerySolution>()) {
                return (all, out);
            }
            let mut wide = vec![None; all.len()];
            for (v, value) in table.variables.iter().zip(&table.rows[n]) {
                if let Some(i) = all.iter().position(|w| w == v) {
                    wide[i].clone_from(value);
                }
            }
            if let Some(m) = merge(&base, &wide) {
                out.push(QuerySolution::from((Arc::clone(&all), m)));
            }
        }
    }
    (all, out)
}
