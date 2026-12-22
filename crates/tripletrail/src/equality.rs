//! Joins written as filters (#185): `FILTER(?a = ?b)` between two parts of a pattern that
//! share no variable. The evaluator joins the parts as a cross product and filters every pair:
//! in the railway knowledge graph's "parent line of a line section" update, lines × line
//! sections on the same net element took 11 s, against 0.04 s with the net element as one
//! variable.
//!
//! `?a = ?b` is `sameTerm(?a, ?b)` as soon as one side is an IRI or a blank node: two
//! different terms are only `=` when both are literals of equal value (`1` and `1.0`). So
//! `FILTER(?a = ?b && rest)` over a plain pattern (triple patterns and paths, which bind every
//! variable they hold) becomes the pattern with `?b` written as `?a`, `?b` bound to `?a` after
//! it, and `FILTER(rest)`, when the pattern itself shows that `?a` or `?b` is never a
//! literal: it is a subject or a predicate of one of its triple patterns, or the object of a
//! predicate whose objects are all IRIs or blank nodes (from the counts the store keeps per
//! predicate). `sameTerm(?a, ?b)` needs no such proof.
//!
//! Otherwise (literals, or parts that are not plain triple patterns: a `BIND`, a sub-select),
//! an equality whose two sides come from parts that share no variable becomes a join on a
//! value key (#1479): each side gets `?k`, the [`value_key`] of its value, and the two parts
//! are joined on `?k`, with the filter kept on the joined rows. Two values that are `=` always
//! have the same key (`1` and `1.0`, an instant in two time zones), so no answer is lost; the
//! filter drops the pairs whose keys meet but whose values differ. The key is an expression of
//! SPARQL built-ins, which the id executor computes too. `?a = ?b || ?c = ?d` is a
//! union of one such join per equality, each row from the first equality that holds for it.

use oxigraph::model::Literal;
use oxigraph::model::vocab::xsd;
use spargebra::algebra::{Expression, Function, GraphPattern};
use spargebra::term::NamedNode;
use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern, Variable};

/// The datatype of the keys [`value_key`] makes up, so that none is a term of the data.
const KEY: &str = "urn:tripletrail:eq-key";

/// Rewrites the filters of `pattern` that join two of its variables. `resource(p)`: whether
/// every object of `p` is surely an IRI or a blank node.
pub(crate) fn rewrite(
    pattern: GraphPattern,
    resource: &dyn Fn(&NamedNode) -> bool,
) -> GraphPattern {
    if crate::Hints::current().equality_rewrite_off {
        return pattern;
    }
    walk(pattern, resource)
}

/// [`rewrite`] on the pattern of a query.
pub(crate) fn rewrite_query(
    query: spargebra::Query,
    resource: &dyn Fn(&NamedNode) -> bool,
) -> spargebra::Query {
    use spargebra::Query as Q;
    // `#pragma tt.equality-rewrite off`: as written, for comparisons.
    if crate::Hints::current().equality_rewrite_off {
        return query;
    }
    match query {
        Q::Select {
            dataset,
            pattern,
            base_iri,
        } => Q::Select {
            dataset,
            pattern: walk(pattern, resource),
            base_iri,
        },
        Q::Construct {
            template,
            dataset,
            pattern,
            base_iri,
        } => Q::Construct {
            template,
            dataset,
            pattern: walk(pattern, resource),
            base_iri,
        },
        Q::Describe {
            dataset,
            pattern,
            base_iri,
        } => Q::Describe {
            dataset,
            pattern: walk(pattern, resource),
            base_iri,
        },
        Q::Ask {
            dataset,
            pattern,
            base_iri,
        } => Q::Ask {
            dataset,
            pattern: walk(pattern, resource),
            base_iri,
        },
    }
}

/// The predicates an update may write, as far as its text tells: `None` when an operation
/// may write any (`LOAD`, `ADD`, `COPY`, `MOVE`, a variable predicate in an `INSERT`).
pub(crate) fn written_predicates(update: &spargebra::Update) -> Option<Vec<NamedNode>> {
    use spargebra::GraphUpdateOperation as Op;
    let mut out = Vec::new();
    for op in &update.operations {
        match op {
            Op::InsertData { data } => out.extend(data.iter().map(|q| q.predicate.clone())),
            Op::DeleteInsert { insert, .. } => {
                for q in insert {
                    match &q.predicate {
                        NamedNodePattern::NamedNode(n) => out.push(n.clone()),
                        NamedNodePattern::Variable(_) => return None,
                    }
                }
            }
            Op::DeleteData { .. } | Op::Clear { .. } | Op::Create { .. } | Op::Drop { .. } => {}
            Op::Load { .. } => return None,
        }
    }
    Some(out)
}

fn walk(p: GraphPattern, resource: &dyn Fn(&NamedNode) -> bool) -> GraphPattern {
    use GraphPattern as G;
    let b = |p: Box<G>| Box::new(walk(*p, resource));
    match p {
        G::Filter { expr, inner } => {
            let inner = walk(*inner, resource);
            join_equalities(expr, inner, resource)
        }
        G::Join { left, right } => G::Join {
            left: b(left),
            right: b(right),
        },
        G::LeftJoin {
            left,
            right,
            expression: e,
        } => G::LeftJoin {
            left: b(left),
            right: b(right),
            expression: e,
        },
        // The right of LATERAL is evaluated with the left's bindings: a variable it shares
        // with them must keep being matched, so it is left as written.
        G::Lateral { left, right } => G::Lateral {
            left: b(left),
            right,
        },
        G::Union { left, right } => G::Union {
            left: b(left),
            right: b(right),
        },
        G::Minus { left, right } => G::Minus {
            left: b(left),
            right: b(right),
        },
        G::Extend {
            inner,
            variable,
            expression: e,
        } => G::Extend {
            inner: b(inner),
            variable,
            expression: e,
        },
        G::Graph { name, inner } => G::Graph {
            name,
            inner: b(inner),
        },
        G::OrderBy {
            inner,
            expression: e,
        } => G::OrderBy {
            inner: b(inner),
            expression: e,
        },
        G::Project { inner, variables } => G::Project {
            inner: b(inner),
            variables,
        },
        G::Distinct { inner } => G::Distinct { inner: b(inner) },
        G::Reduced { inner } => G::Reduced { inner: b(inner) },
        G::Slice {
            inner,
            start,
            length,
        } => G::Slice {
            inner: b(inner),
            start,
            length,
        },
        G::Group {
            inner,
            variables,
            aggregates,
        } => G::Group {
            inner: b(inner),
            variables,
            aggregates,
        },
        other => other,
    }
}

/// The conjuncts of `e`, in order.
fn conjuncts(e: Expression, out: &mut Vec<Expression>) {
    match e {
        Expression::And(l, r) => {
            conjuncts(*l, out);
            conjuncts(*r, out);
        }
        other => out.push(other),
    }
}

/// The parts of a plain pattern (triple patterns and paths, joined): `None` if it has others.
fn plain(
    p: &GraphPattern,
    triples: &mut Vec<TriplePattern>,
    paths: &mut Vec<(TermPattern, TermPattern)>,
) -> bool {
    match p {
        GraphPattern::Bgp { patterns } => {
            triples.extend(patterns.iter().cloned());
            true
        }
        GraphPattern::Path {
            subject, object, ..
        } => {
            paths.push((subject.clone(), object.clone()));
            true
        }
        GraphPattern::Join { left, right } => {
            plain(left, triples, paths) && plain(right, triples, paths)
        }
        _ => false,
    }
}

fn is(t: &TermPattern, v: &Variable) -> bool {
    matches!(t, TermPattern::Variable(x) if x == v)
}

/// `FILTER(expr)` over `inner`, with the equalities of two variables of a plain `inner` made
/// joins where that is exact (see the module).
fn join_equalities(
    expr: Expression,
    mut inner: GraphPattern,
    resource: &dyn Fn(&NamedNode) -> bool,
) -> GraphPattern {
    let (mut triples, mut paths) = (Vec::new(), Vec::new());
    if !plain(&inner, &mut triples, &mut paths) {
        return value_joins(expr, inner);
    }
    let mut parts = Vec::new();
    conjuncts(expr, &mut parts);
    let mut kept = Vec::new();
    let mut bound_after = Vec::new();
    for part in parts {
        let pair = match &part {
            Expression::Equal(l, r) | Expression::SameTerm(l, r) => match (&**l, &**r) {
                (Expression::Variable(a), Expression::Variable(b)) if a != b => Some((
                    a.clone(),
                    b.clone(),
                    matches!(part, Expression::SameTerm(..)),
                )),
                _ => None,
            },
            _ => None,
        };
        let Some((a, b, same_term)) = pair else {
            kept.push(part);
            continue;
        };
        let held = |v: &Variable| {
            triples.iter().any(|t| {
                is(&t.subject, v)
                    || is(&t.object, v)
                    || matches!(&t.predicate, NamedNodePattern::Variable(x) if x == v)
            }) || paths.iter().any(|(s, o)| is(s, v) || is(o, v))
        };
        // Never a literal: a subject or a predicate, or the object of a predicate whose objects
        // are all resources.
        let never_literal = |v: &Variable| {
            triples.iter().any(|t| {
                is(&t.subject, v)
                    || matches!(&t.predicate, NamedNodePattern::Variable(x) if x == v)
                    || (is(&t.object, v)
                        && matches!(&t.predicate, NamedNodePattern::NamedNode(p) if resource(p)))
            })
        };
        if !(held(&a)
            && held(&b)
            && !connected(&triples, &paths, &a, &b)
            && (same_term || never_literal(&a) || never_literal(&b)))
        {
            kept.push(part);
            continue;
        }
        let rename = |t: TermPattern| {
            if is(&t, &b) {
                TermPattern::Variable(a.clone())
            } else {
                t
            }
        };
        inner = rename_in(inner, &b, &a);
        for t in &mut triples {
            t.subject = rename(t.subject.clone());
            t.object = rename(t.object.clone());
            if matches!(&t.predicate, NamedNodePattern::Variable(x) if *x == b) {
                t.predicate = NamedNodePattern::Variable(a.clone());
            }
        }
        for (s, o) in &mut paths {
            *s = rename(s.clone());
            *o = rename(o.clone());
        }
        bound_after.push((b, a));
    }
    // Each renamed variable is bound to the one it became, before the rest of the filter.
    // A variable renamed to one renamed later points at the last.
    let last = |v: &Variable| {
        let mut v = v.clone();
        while let Some((_, to)) = bound_after.iter().find(|(from, _)| *from == v) {
            v = to.clone();
        }
        v
    };
    for (from, to) in bound_after.iter() {
        inner = GraphPattern::Extend {
            inner: Box::new(inner),
            variable: from.clone(),
            expression: Expression::Variable(last(to)),
        };
    }
    let renamed = !bound_after.is_empty();
    match kept
        .into_iter()
        .reduce(|l, r| Expression::And(Box::new(l), Box::new(r)))
    {
        // The rest of the filter may read a renamed variable, which only the `BIND`s above
        // the parts bind: it stays over them.
        Some(expr) if renamed => GraphPattern::Filter {
            expr,
            inner: Box::new(inner),
        },
        Some(expr) => value_joins(expr, inner),
        None => inner,
    }
}

/// `FILTER(expr)` over `inner`, with the first conjunct of `expr` that is an equality (or an
/// `||` of equalities) between parts of `inner` sharing no variable made a join on a value key
/// (see the module and [`keyed`]). The answers stay those of the cross product; the key
/// variables are projected away.
fn value_joins(expr: Expression, inner: GraphPattern) -> GraphPattern {
    let mut parts = Vec::new();
    conjuncts(expr.clone(), &mut parts);
    let ops = operands(inner.clone());
    if ops.len() >= 2 {
        for part in &parts {
            if let Some(joined) = keyed(part, &ops, &expr) {
                let mut variables = Vec::new();
                inner.on_in_scope_variable(|v| {
                    if !variables.contains(v) {
                        variables.push(v.clone());
                    }
                });
                return GraphPattern::Project {
                    inner: Box::new(joined),
                    variables,
                };
            }
        }
    }
    GraphPattern::Filter {
        expr,
        inner: Box::new(inner),
    }
}

/// The parts of `p` that are joined: the operands of its joins, the connected parts of a
/// basic graph pattern, and a `BIND` or a `FILTER` over a join applied to the parts it reads
/// only. Any other pattern is one part.
fn operands(p: GraphPattern) -> Vec<GraphPattern> {
    use GraphPattern as G;
    match p {
        G::Join { left, right } => {
            let mut out = operands(*left);
            out.extend(operands(*right));
            out
        }
        G::Bgp { patterns } => {
            // Connected by a shared variable or blank node.
            let mut groups: Vec<Vec<TriplePattern>> = Vec::new();
            for t in patterns {
                let names = triple_names(&t);
                let (mut joined, rest): (Vec<_>, Vec<_>) = groups
                    .into_iter()
                    .partition(|g| g.iter().any(|u| shares(&triple_names(u), &names)));
                let mut group: Vec<TriplePattern> = joined.drain(..).flatten().collect();
                group.push(t);
                groups = rest;
                groups.push(group);
            }
            if groups.is_empty() {
                return vec![G::Bgp {
                    patterns: Vec::new(),
                }];
            }
            groups
                .into_iter()
                .map(|patterns| G::Bgp { patterns })
                .collect()
        }
        G::Extend {
            inner,
            variable,
            expression,
        } => over_parts(*inner, &expression, |inner| G::Extend {
            inner: Box::new(inner),
            variable: variable.clone(),
            expression: expression.clone(),
        }),
        G::Filter { expr, inner } => over_parts(*inner, &expr, |inner| G::Filter {
            expr: expr.clone(),
            inner: Box::new(inner),
        }),
        other => vec![other],
    }
}

/// The parts of `inner` with `wrap` (a `BIND` or a `FILTER` of `e`) over those that bind a
/// variable `e` reads; over the first part when it reads none, and over all of them when `e`
/// holds an `EXISTS`.
fn over_parts(
    inner: GraphPattern,
    e: &Expression,
    wrap: impl Fn(GraphPattern) -> GraphPattern,
) -> Vec<GraphPattern> {
    let mut read = Vec::new();
    if !expression_variables(e, &mut read) {
        return vec![wrap(inner)];
    }
    let ops = operands(inner);
    let (mut taken, mut rest): (Vec<_>, Vec<_>) =
        ops.into_iter().partition(|o| binds_any(o, &read));
    if taken.is_empty() && !rest.is_empty() {
        taken.push(rest.remove(0));
    }
    rest.push(wrap(join_all(taken)));
    rest
}

/// The variables and blank node labels of a triple pattern.
fn triple_names(t: &TriplePattern) -> Vec<String> {
    let mut out = Vec::new();
    for term in [&t.subject, &t.object] {
        match term {
            TermPattern::Variable(v) => out.push(format!("?{}", v.as_str())),
            TermPattern::BlankNode(b) => out.push(format!("_:{}", b.as_str())),
            _ => {}
        }
    }
    if let NamedNodePattern::Variable(v) = &t.predicate {
        out.push(format!("?{}", v.as_str()));
    }
    out
}

fn shares(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| b.contains(x))
}

/// Whether `p` has one of `vars` in scope.
fn binds_any(p: &GraphPattern, vars: &[Variable]) -> bool {
    let mut found = false;
    p.on_in_scope_variable(|v| found |= vars.contains(v));
    found
}

fn join_all(parts: Vec<GraphPattern>) -> GraphPattern {
    parts
        .into_iter()
        .reduce(|left, right| GraphPattern::Join {
            left: Box::new(left),
            right: Box::new(right),
        })
        .unwrap_or(GraphPattern::Bgp {
            patterns: Vec::new(),
        })
}

/// The variables `e` reads, into `out`; `false` when it holds an `EXISTS`, whose pattern may
/// read any variable.
fn expression_variables(e: &Expression, out: &mut Vec<Variable>) -> bool {
    use Expression as E;
    match e {
        E::Variable(v) | E::Bound(v) => {
            if !out.contains(v) {
                out.push(v.clone());
            }
            true
        }
        E::NamedNode(_) | E::Literal(_) => true,
        E::Exists(_) => false,
        E::Or(a, b)
        | E::And(a, b)
        | E::Equal(a, b)
        | E::SameTerm(a, b)
        | E::Greater(a, b)
        | E::GreaterOrEqual(a, b)
        | E::Less(a, b)
        | E::LessOrEqual(a, b)
        | E::Add(a, b)
        | E::Subtract(a, b)
        | E::Multiply(a, b)
        | E::Divide(a, b) => expression_variables(a, out) && expression_variables(b, out),
        E::In(a, list) => {
            expression_variables(a, out) && list.iter().all(|x| expression_variables(x, out))
        }
        E::UnaryPlus(a) | E::UnaryMinus(a) | E::Not(a) => expression_variables(a, out),
        E::If(a, b, c) => {
            expression_variables(a, out)
                && expression_variables(b, out)
                && expression_variables(c, out)
        }
        E::Coalesce(list) | E::FunctionCall(_, list) => {
            list.iter().all(|x| expression_variables(x, out))
        }
    }
}

/// The join on value keys that answers `FILTER(filter)` over the join of `ops`, `part` being
/// a conjunct of `filter` that is an equality, or an `||` of equalities, each between parts of
/// `ops` that share no variable: `None` when it is not one. The filter is kept on the joined
/// rows. For an `||`, each equality's join keeps the rows for which it is the first that
/// holds, and the other conjuncts hold: the rows for which the `||` holds.
fn keyed(part: &Expression, ops: &[GraphPattern], filter: &Expression) -> Option<GraphPattern> {
    let mut equalities = Vec::new();
    disjuncts(part, &mut equalities);
    let mut taken: Vec<Variable> = Vec::new();
    filter_variables(filter, &mut taken);
    for o in ops {
        o.on_in_scope_variable(|v| {
            if !taken.contains(v) {
                taken.push(v.clone());
            }
        });
    }
    let mut name = || {
        let v = fresh(&taken);
        taken.push(v.clone());
        v
    };
    let (key, value_left, value_right, branch) = (name(), name(), name(), name());
    // Each equality's two groups of parts, and its side over each.
    let mut sides = Vec::new();
    for eq in &equalities {
        let (Expression::Equal(l, r) | Expression::SameTerm(l, r)) = eq else {
            return None;
        };
        let ((left, left_is_l), right) = split(ops, l, r)?;
        if joined_otherwise(part, filter, &left, &right) {
            return None;
        }
        let (le, re) = if left_is_l { (l, r) } else { (r, l) };
        sides.push((left, (**le).clone(), right, (**re).clone()));
    }
    // `side` over `p`, with its key bound to `key`.
    let keyed_side = |p: GraphPattern, e: &Expression, value: &Variable| {
        // An expression is computed once, its key reading it several times.
        let (p, v) = match e {
            Expression::Variable(v) => (p, v.clone()),
            e => (
                GraphPattern::Extend {
                    inner: Box::new(p),
                    variable: value.clone(),
                    expression: e.clone(),
                },
                value.clone(),
            ),
        };
        GraphPattern::Extend {
            inner: Box::new(p),
            variable: key.clone(),
            expression: value_key(Expression::Variable(v)),
        }
    };
    if let [(left, le, right, re)] = sides.as_slice() {
        return Some(GraphPattern::Filter {
            expr: filter.clone(),
            inner: Box::new(GraphPattern::Join {
                left: Box::new(keyed_side(left.clone(), le, &value_left)),
                right: Box::new(keyed_side(right.clone(), re, &value_right)),
            }),
        });
    }
    // The rows equality `i` keeps: those for which it is the first that holds, and the other
    // conjuncts hold. The `||` holds on them, and on no other row.
    let holds = |e: &Expression| {
        Expression::Coalesce(vec![e.clone(), Expression::Literal(Literal::from(false))])
    };
    let mut others = Vec::new();
    conjuncts(filter.clone(), &mut others);
    others.retain(|c| c != part);
    let condition = |i: usize| {
        let mut condition = holds(equalities[i]);
        if let Some(before) = equalities[..i]
            .iter()
            .map(|e| (*e).clone())
            .reduce(|a, b| Expression::Or(Box::new(a), Box::new(b)))
        {
            condition = Expression::And(
                Box::new(condition),
                Box::new(Expression::Not(Box::new(holds(&before)))),
            );
        }
        for c in others.iter().rev() {
            condition = Expression::And(Box::new(c.clone()), Box::new(condition));
        }
        condition
    };
    let union = |branches: Vec<GraphPattern>| {
        branches.into_iter().reduce(|a, b| GraphPattern::Union {
            left: Box::new(a),
            right: Box::new(b),
        })
    };
    // The same side of every equality (`?x = ?y || ?x = STR(?b)`), or with the sides the
    // other way round: its parts and its key once, joined to a union of the other sides,
    // each marked with its equality.
    let (first_left, first_le, first_right, first_re) = sides[0].clone();
    let same_left = sides
        .iter()
        .all(|(l, le, _, _)| *l == first_left && *le == first_le);
    let same_right = sides
        .iter()
        .all(|(_, _, r, re)| *r == first_right && *re == first_re);
    if same_left || same_right {
        let (shared, shared_side) = if same_left {
            (first_left, first_le)
        } else {
            (first_right, first_re)
        };
        let marked = sides
            .iter()
            .enumerate()
            .map(|(i, (l, le, r, re))| {
                let (p, e) = if same_left { (r, re) } else { (l, le) };
                GraphPattern::Extend {
                    inner: Box::new(keyed_side(p.clone(), e, &value_right)),
                    variable: branch.clone(),
                    expression: Expression::Literal(Literal::from(i as i64)),
                }
            })
            .collect();
        let pick = (0..sides.len()).rev().fold(None, |otherwise, i| {
            Some(match otherwise {
                None => condition(i),
                Some(otherwise) => Expression::If(
                    Box::new(Expression::SameTerm(
                        Box::new(Expression::Variable(branch.clone())),
                        Box::new(Expression::Literal(Literal::from(i as i64))),
                    )),
                    Box::new(condition(i)),
                    Box::new(otherwise),
                ),
            })
        })?;
        return Some(GraphPattern::Filter {
            expr: pick,
            inner: Box::new(GraphPattern::Join {
                left: Box::new(keyed_side(shared, &shared_side, &value_left)),
                right: Box::new(union(marked)?),
            }),
        });
    }
    union(
        sides
            .into_iter()
            .enumerate()
            .map(|(i, (left, le, right, re))| GraphPattern::Filter {
                expr: condition(i),
                inner: Box::new(GraphPattern::Join {
                    left: Box::new(keyed_side(left, &le, &value_left)),
                    right: Box::new(keyed_side(right, &re, &value_right)),
                }),
            })
            .collect(),
    )
}

/// Whether another conjunct of `filter` than `part` relates `left` and `right` through a
/// function call (`geof:sfIntersects(?wa, ?wb)`): the spatial rewrite joins those, and a key
/// join first could make far more rows than the spatial join keeps.
fn joined_otherwise(
    part: &Expression,
    filter: &Expression,
    left: &GraphPattern,
    right: &GraphPattern,
) -> bool {
    let mut others = Vec::new();
    conjuncts(filter.clone(), &mut others);
    others.iter().any(|c| {
        let mut read = Vec::new();
        c != part
            && calls_a_function(c)
            && (!expression_variables(c, &mut read)
                || (binds_any(left, &read) && binds_any(right, &read)))
    })
}

fn calls_a_function(e: &Expression) -> bool {
    use Expression as E;
    match e {
        E::FunctionCall(Function::Custom(_), _) => true,
        E::Or(a, b)
        | E::And(a, b)
        | E::Equal(a, b)
        | E::SameTerm(a, b)
        | E::Greater(a, b)
        | E::GreaterOrEqual(a, b)
        | E::Less(a, b)
        | E::LessOrEqual(a, b)
        | E::Add(a, b)
        | E::Subtract(a, b)
        | E::Multiply(a, b)
        | E::Divide(a, b) => calls_a_function(a) || calls_a_function(b),
        E::UnaryPlus(a) | E::UnaryMinus(a) | E::Not(a) => calls_a_function(a),
        E::In(a, list) => calls_a_function(a) || list.iter().any(calls_a_function),
        E::If(a, b, c) => calls_a_function(a) || calls_a_function(b) || calls_a_function(c),
        E::Coalesce(list) | E::FunctionCall(_, list) => list.iter().any(calls_a_function),
        E::Exists(_) => true,
        E::NamedNode(_) | E::Literal(_) | E::Variable(_) | E::Bound(_) => false,
    }
}

/// The disjuncts of `e`, in order.
fn disjuncts<'a>(e: &'a Expression, out: &mut Vec<&'a Expression>) {
    match e {
        Expression::Or(l, r) => {
            disjuncts(l, out);
            disjuncts(r, out);
        }
        other => out.push(other),
    }
}

/// The variables of `e`, `EXISTS` patterns left out (only names to avoid).
fn filter_variables(e: &Expression, out: &mut Vec<Variable>) {
    let _ = expression_variables(e, out);
}

/// A variable not in `taken`.
fn fresh(taken: &[Variable]) -> Variable {
    let mut i = 0;
    loop {
        let v = Variable::new_unchecked(format!("__eq{i}"));
        if !taken.contains(&v) {
            return v;
        }
        i += 1;
    }
}

/// `ops` split for an equality of `l` and `r`: the parts joined (through shared variables)
/// to those `l` reads, and the others, which must hold every variable `r` reads; or the
/// same the other way round. The flag tells whether the first group holds `l`'s side.
fn split(
    ops: &[GraphPattern],
    l: &Expression,
    r: &Expression,
) -> Option<((GraphPattern, bool), GraphPattern)> {
    let (mut lv, mut rv) = (Vec::new(), Vec::new());
    if !expression_variables(l, &mut lv) || !expression_variables(r, &mut rv) {
        return None;
    }
    if lv.is_empty() || rv.is_empty() {
        return None;
    }
    let vars: Vec<Vec<Variable>> = ops
        .iter()
        .map(|o| {
            let mut v = Vec::new();
            o.on_in_scope_variable(|x| v.push(x.clone()));
            v
        })
        .collect();
    // Every variable of a side is bound by some part.
    let held = |side: &[Variable]| side.iter().all(|x| vars.iter().any(|v| v.contains(x)));
    if !held(&lv) || !held(&rv) {
        return None;
    }
    // The parts connected to those reading `lv`.
    let mut group: Vec<bool> = vars.iter().map(|v| shares_var(v, &lv)).collect();
    let mut grew = true;
    while grew {
        grew = false;
        for i in 0..ops.len() {
            if !group[i] && (0..ops.len()).any(|j| group[j] && shares_var(&vars[i], &vars[j])) {
                group[i] = true;
                grew = true;
            }
        }
    }
    if (0..ops.len()).any(|i| group[i] && shares_var(&vars[i], &rv)) {
        return None;
    }
    let (mut first, mut second) = (Vec::new(), Vec::new());
    for (i, o) in ops.iter().enumerate() {
        if group[i] {
            first.push(o.clone());
        } else {
            second.push(o.clone());
        }
    }
    Some(((join_all(first), true), join_all(second)))
}

fn shares_var(a: &[Variable], b: &[Variable]) -> bool {
    a.iter().any(|x| b.contains(x))
}

fn key_literal(key: &str) -> Literal {
    Literal::new_typed_literal(key, NamedNode::new_unchecked(KEY))
}

/// The key of `v`'s value: two terms that are `=` have the same key, so a join on it loses
/// none of the pairs the filter keeps. Always bound (an error, such as an unbound `v`, has a
/// key of its own), so that the optimizer joins on it.
///
/// - a string, an IRI, a blank node, a language-tagged string or a literal of a type without
///   a value: the term itself (they are `=` only when identical; first, as the most common);
/// - a number: the value as an `xsd:float` (`=` compares an integer with a float in single
///   precision), `-0` as `0`; past 2^53, where the conversions differ by a rounding, one key
///   for all;
/// - a boolean, a duration, and a date, a time or a date-time without a time zone: the value,
///   written canonically; with a time zone, the value in UTC (never `=` to one without);
/// - `xsd:gYear` and the other calendar types: one key per type.
fn value_key(v: Expression) -> Expression {
    use Expression as E;
    let iri = |n: oxigraph::model::NamedNodeRef<'_>| E::NamedNode(n.into_owned());
    let call = |f: Function, args: Vec<E>| E::FunctionCall(f, args);
    let cast = |n: oxigraph::model::NamedNodeRef<'_>| {
        call(Function::Custom(n.into_owned()), vec![v.clone()])
    };
    let typed = |value: &str, n: oxigraph::model::NamedNodeRef<'_>| {
        E::Literal(Literal::new_typed_literal(value, n))
    };
    let datatype = call(Function::Datatype, vec![v.clone()]);
    let is = |types: &[oxigraph::model::NamedNodeRef<'_>]| {
        E::In(
            Box::new(datatype.clone()),
            types.iter().map(|t| iri(*t)).collect(),
        )
    };
    let when =
        |c: E, then: E, otherwise: E| E::If(Box::new(c), Box::new(then), Box::new(otherwise));
    // In UTC when it has a time zone.
    let instant = |t: oxigraph::model::NamedNodeRef<'_>| {
        let value = cast(t);
        when(
            E::Not(Box::new(E::Equal(
                Box::new(call(Function::Tz, vec![v.clone()])),
                Box::new(E::Literal(Literal::new_simple_literal(""))),
            ))),
            call(
                Function::Adjust,
                vec![value.clone(), typed("PT0S", xsd::DAY_TIME_DURATION)],
            ),
            value,
        )
    };
    let float = cast(xsd::FLOAT);
    let number = when(
        E::GreaterOrEqual(
            Box::new(call(Function::Abs, vec![float.clone()])),
            Box::new(typed("9007199254740992", xsd::FLOAT)),
        ),
        E::Literal(key_literal("big")),
        E::Add(Box::new(float), Box::new(typed("0", xsd::FLOAT))),
    );
    let other = when(
        call(Function::IsNumeric, vec![v.clone()]),
        number,
        when(
            is(&[xsd::DATE_TIME, xsd::DATE_TIME_STAMP]),
            instant(xsd::DATE_TIME),
            when(
                is(&[xsd::DATE]),
                instant(xsd::DATE),
                when(
                    is(&[xsd::TIME]),
                    instant(xsd::TIME),
                    when(
                        is(&[xsd::BOOLEAN]),
                        cast(xsd::BOOLEAN),
                        when(
                            is(&[
                                xsd::DURATION,
                                xsd::YEAR_MONTH_DURATION,
                                xsd::DAY_TIME_DURATION,
                            ]),
                            cast(xsd::DURATION),
                            when(
                                is(&[
                                    xsd::G_YEAR,
                                    xsd::G_YEAR_MONTH,
                                    xsd::G_MONTH,
                                    xsd::G_MONTH_DAY,
                                    xsd::G_DAY,
                                ]),
                                datatype.clone(),
                                v.clone(),
                            ),
                        ),
                    ),
                ),
            ),
        ),
    );
    E::Coalesce(vec![
        when(
            E::Equal(Box::new(datatype.clone()), Box::new(iri(xsd::STRING))),
            v.clone(),
            other,
        ),
        // An ill-typed date or a value past what a cast takes: one key for its type, the
        // same for every term `=` to it (only itself).
        when(call(Function::IsLiteral, vec![v.clone()]), datatype, v),
        E::Literal(key_literal("error")),
    ])
}

/// Whether `a` and `b` are joined by the pattern already: through a chain of triple patterns
/// and paths that share variables. Then the evaluator, and the count shortcuts, take the
/// filter as it is; only parts the pattern leaves unjoined are a cross product.
fn connected(
    triples: &[TriplePattern],
    paths: &[(TermPattern, TermPattern)],
    a: &Variable,
    b: &Variable,
) -> bool {
    let mut edges: Vec<Vec<&Variable>> = Vec::new();
    for t in triples {
        let mut vars = Vec::new();
        if let TermPattern::Variable(v) = &t.subject {
            vars.push(v);
        }
        if let NamedNodePattern::Variable(v) = &t.predicate {
            vars.push(v);
        }
        if let TermPattern::Variable(v) = &t.object {
            vars.push(v);
        }
        edges.push(vars);
    }
    for (s, o) in paths {
        let vars = [s, o]
            .into_iter()
            .filter_map(|t| match t {
                TermPattern::Variable(v) => Some(v),
                _ => None,
            })
            .collect();
        edges.push(vars);
    }
    let mut reached = vec![a];
    let mut grew = true;
    while grew {
        grew = false;
        for vars in &edges {
            if vars.iter().any(|v| reached.contains(v)) {
                for v in vars {
                    if !reached.contains(v) {
                        reached.push(v);
                        grew = true;
                    }
                }
            }
        }
    }
    reached.contains(&b)
}

/// A plain pattern with `from` written as `to`.
fn rename_in(p: GraphPattern, from: &Variable, to: &Variable) -> GraphPattern {
    let term = |t: TermPattern| {
        if is(&t, from) {
            TermPattern::Variable(to.clone())
        } else {
            t
        }
    };
    match p {
        GraphPattern::Bgp { patterns } => GraphPattern::Bgp {
            patterns: patterns
                .into_iter()
                .map(|t| TriplePattern {
                    subject: term(t.subject),
                    predicate: match t.predicate {
                        NamedNodePattern::Variable(x) if x == *from => {
                            NamedNodePattern::Variable(to.clone())
                        }
                        other => other,
                    },
                    object: term(t.object),
                })
                .collect(),
        },
        GraphPattern::Path {
            subject,
            path,
            object,
        } => GraphPattern::Path {
            subject: term(subject),
            path,
            object: term(object),
        },
        GraphPattern::Join { left, right } => GraphPattern::Join {
            left: Box::new(rename_in(*left, from, to)),
            right: Box::new(rename_in(*right, from, to)),
        },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spargebra::SparqlParser;

    fn rewritten(query: &str, resources: &[&str]) -> String {
        let q = SparqlParser::new().parse_query(query).unwrap();
        let resource = |p: &NamedNode| resources.contains(&p.as_str());
        rewrite_query(q, &resource).to_string()
    }

    #[test]
    fn an_equality_with_a_subject_becomes_a_join() {
        let out = rewritten(
            "SELECT * WHERE { ?a <http://e/p> ?x . ?y <http://e/q> ?b FILTER(?a = ?b && ?x < 3) }",
            &[],
        );
        assert!(!out.contains("?a = ?b"), "{out}");
        assert!(out.contains("<http://e/q> ?a"), "{out}");
    }

    #[test]
    fn an_equality_of_two_objects_needs_resource_objects() {
        let q = "SELECT * WHERE { ?x <http://e/p> ?a . ?y <http://e/q> ?b FILTER(?a = ?b) }";
        assert!(rewritten(q, &[]).contains("?a = ?b"));
        let out = rewritten(q, &["http://e/q"]);
        assert!(
            !out.contains("?a = ?b") && out.contains("<http://e/q> ?a"),
            "{out}"
        );
    }

    #[test]
    fn same_term_needs_no_proof_and_optional_parts_are_left_alone() {
        let q =
            "SELECT * WHERE { ?x <http://e/p> ?a . ?y <http://e/q> ?b FILTER(sameTerm(?a, ?b)) }";
        assert!(!rewritten(q, &[]).contains("sameTerm"));
        let q =
            "SELECT * WHERE { ?x <http://e/p> ?a OPTIONAL { ?y <http://e/q> ?b } FILTER(?a = ?b) }";
        assert!(rewritten(q, &["http://e/q", "http://e/p"]).contains("?a = ?b"));
    }

    #[test]
    fn an_equality_of_literals_between_unjoined_parts_is_a_join_on_a_value_key() {
        for q in [
            "SELECT * WHERE { ?x <http://e/p> ?a . ?y <http://e/q> ?b FILTER(?a = ?b) }",
            "SELECT * WHERE { ?x <http://e/p> ?a . ?y <http://e/q> ?b BIND(?b AS ?c) \
             FILTER(?a = ?c) }",
            "SELECT * WHERE { { SELECT DISTINCT ?a { ?x <http://e/p> ?a } } \
             ?y <http://e/q> ?b FILTER(?b = ?a + 1 && ?a > 2) }",
        ] {
            let out = rewritten(q, &[]);
            assert_eq!(out.matches(KEY).count(), 4, "{out}");
        }
        let q = "SELECT * WHERE { ?x <http://e/p> ?a . ?y <http://e/q> ?b \
                 FILTER(?a = ?b || ?a = STR(?y)) }";
        let out = rewritten(q, &[]);
        // `?a` once, joined to the keys of `?b` and of `STR(?y)`.
        assert_eq!(out.matches(KEY).count(), 6, "{out}");
        assert!(out.contains("UNION"), "{out}");
        // Joined already, or an `||` with a test that is not an equality: as written.
        for q in [
            "SELECT * WHERE { ?s <http://e/p> ?a . ?s <http://e/q> ?b FILTER(?a = ?b) }",
            "SELECT * WHERE { ?x <http://e/p> ?a . ?y <http://e/q> ?b \
             FILTER(?a = ?b || ?a < 3) }",
            "SELECT * WHERE { ?x <http://e/p> ?a . ?y <http://e/q> ?b FILTER(?a = 3) }",
        ] {
            assert!(!rewritten(q, &[]).contains(KEY), "{q}");
        }
    }

    #[test]
    fn parts_the_pattern_joins_already_are_left_alone() {
        let q =
            "SELECT * WHERE { ?s <http://e/p> ?a . ?s <http://e/p> ?b FILTER(sameTerm(?a, ?b)) }";
        assert!(rewritten(q, &[]).contains("sameTerm"));
    }
}
