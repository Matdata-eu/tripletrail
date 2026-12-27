//! Spatial joins written inside `GRAPH`, as joins of patterns that each name the graph.
//!
//! The rewrite reads the two sides of a join outside `GRAPH` only. So
//! `GRAPH <g> { ?r geo:asWKT ?a . ?f geo:asWKT ?b FILTER(geof:sfIntersects(?a, ?b)) }` is planned
//! as `GRAPH <g> { ?r geo:asWKT ?a } GRAPH <g> { ?f geo:asWKT ?b } FILTER(…)`, which gives the
//! same rows. With a variable for the graph, its two sides must come from the same graph: only
//! the tests and `BIND`s go outside.

use crate::cost;
use crate::rewrite::{expression_variables, has_triple, is_pair_test, is_relation, is_virtual};
use oxigraph::sparql::Variable;
use spargebra::algebra::{AggregateExpression, Expression, GraphPattern as G, OrderExpression};
use spargebra::term::{Literal, NamedNode, NamedNodePattern};
use std::collections::HashSet;

/// `p` with the spatial joins in its `GRAPH`s taken out of them. For a query without a dataset
/// of its own.
pub(crate) fn joins_out_of_graphs(p: G) -> G {
    apart(p, false)
}

/// [`joins_out_of_graphs`]; `tested`: a test between two geometries applies to `p`.
fn apart(p: G, tested: bool) -> G {
    let rec = |p: Box<G>| Box::new(apart(*p, tested));
    match p {
        G::Graph { name, inner } => {
            if !tested && !holds_pair_test(&inner) {
                return G::Graph { name, inner };
            }
            match name {
                NamedNodePattern::NamedNode(name) => match distributed(&name, &inner, false) {
                    Some(p) => p,
                    None => G::Graph {
                        name: name.into(),
                        inner,
                    },
                },
                NamedNodePattern::Variable(name) => tests_out(name, *inner),
            }
        }
        G::Filter { expr, inner } => {
            let tested = tested || is_pair_test(&expr);
            G::Filter {
                expr,
                inner: Box::new(apart(*inner, tested)),
            }
        }
        G::Extend {
            inner,
            variable,
            expression,
        } => {
            let tested = tested || measures_pair(&expression);
            G::Extend {
                inner: Box::new(apart(*inner, tested)),
                variable,
                expression,
            }
        }
        G::Join { left, right } => G::Join {
            left: rec(left),
            right: rec(right),
        },
        G::LeftJoin {
            left,
            right,
            expression,
        } => {
            let tested = tested || expression.as_ref().is_some_and(is_pair_test);
            G::LeftJoin {
                left: Box::new(apart(*left, tested)),
                right: Box::new(apart(*right, tested)),
                expression,
            }
        }
        G::Union { left, right } => G::Union {
            left: rec(left),
            right: rec(right),
        },
        G::Minus { left, right } => G::Minus {
            left: rec(left),
            right: rec(right),
        },
        G::Project { inner, variables } => G::Project {
            inner: rec(inner),
            variables,
        },
        G::Distinct { inner } => G::Distinct { inner: rec(inner) },
        G::Reduced { inner } => G::Reduced { inner: rec(inner) },
        G::OrderBy { inner, expression } => G::OrderBy {
            inner: rec(inner),
            expression,
        },
        G::Slice {
            inner,
            start,
            length,
        } => G::Slice {
            inner: rec(inner),
            start,
            length,
        },
        G::Group {
            inner,
            variables,
            aggregates,
        } => G::Group {
            inner: rec(inner),
            variables,
            aggregates,
        },
        // A service reads its pattern itself, and a LATERAL is evaluated row by row.
        p @ (G::Bgp { .. }
        | G::Path { .. }
        | G::Values { .. }
        | G::Lateral { .. }
        | G::Service { .. }) => p,
    }
}

/// Whether `e` is the distance of two geometries, whose variable a `FILTER` may compare.
fn measures_pair(e: &Expression) -> bool {
    is_pair_test(&Expression::LessOrEqual(
        Box::new(e.clone()),
        Box::new(Literal::from(1).into()),
    ))
}

/// Whether `p` holds a test between two geometries, or the distance of two.
fn holds_pair_test(p: &G) -> bool {
    match p {
        G::Filter { expr, inner } => is_pair_test(expr) || holds_pair_test(inner),
        G::Extend {
            inner, expression, ..
        } => measures_pair(expression) || holds_pair_test(inner),
        G::LeftJoin {
            left,
            right,
            expression,
        } => {
            expression.as_ref().is_some_and(is_pair_test)
                || holds_pair_test(left)
                || holds_pair_test(right)
        }
        G::Join { left, right } | G::Union { left, right } | G::Minus { left, right } => {
            holds_pair_test(left) || holds_pair_test(right)
        }
        G::Project { inner, .. }
        | G::Distinct { inner }
        | G::Reduced { inner }
        | G::OrderBy { inner, .. }
        | G::Slice { inner, .. }
        | G::Group { inner, .. } => holds_pair_test(inner),
        G::Bgp { .. }
        | G::Path { .. }
        | G::Values { .. }
        | G::Lateral { .. }
        | G::Graph { .. }
        | G::Service { .. } => false,
    }
}

/// Whether `e` reads the values of its row only: an `EXISTS` reads the graph.
fn reads_row(e: &Expression) -> bool {
    expression_variables(e, &mut HashSet::new())
}

/// `GRAPH <name> { p }` with the graph named at the triples of `p`, those that share no variable
/// apart. `None` where `p` has a part that reads the graph in another way. `present`: `p` only
/// matters where the graph has a triple, so what reads none of its own needs no `GRAPH`.
fn distributed(name: &NamedNode, p: &G, present: bool) -> Option<G> {
    let rec = |p: &G| Some(Box::new(distributed(name, p, present)?));
    let graph = |inner: G| G::Graph {
        name: name.clone().into(),
        inner: Box::new(inner),
    };
    let empty = || G::Bgp {
        patterns: Vec::new(),
    };
    Some(match p {
        // A relation triple is planned with the triples beside it.
        p if has_triple(p, |t| is_relation(t) || is_virtual(t)) => return None,
        G::Bgp { .. } | G::Path { .. } | G::Values { .. } | G::Join { .. } => {
            let mut parts = Vec::new();
            cost::join_parts(p, &mut parts);
            let present = present || parts.iter().any(needs_triple);
            let (mut plain, others): (Vec<_>, Vec<_>) = parts
                .into_iter()
                .partition(|p| matches!(p, G::Bgp { .. } | G::Path { .. } | G::Values { .. }));
            if present {
                plain.retain(|p| !matches!(p, G::Bgp { patterns } if patterns.is_empty()));
            }
            let mut out = Vec::new();
            while let Some(first) = plain.first() {
                let (mut taken, _) = cost::connected(&plain, &cost::names(first));
                // A part without variables is connected to nothing, itself included.
                taken[0] = true;
                let mut taken = taken.into_iter();
                let (group, rest) = plain
                    .into_iter()
                    .partition::<Vec<_>, _>(|_| taken.next() == Some(true));
                plain = rest;
                let (values, read) = group
                    .into_iter()
                    .partition::<Vec<_>, _>(|p| present && matches!(p, G::Values { .. }));
                if !read.is_empty() {
                    // Without a triple, the empty group: one row if the graph is there.
                    out.push(graph(cost::rejoin(read).unwrap_or_else(empty)));
                }
                out.extend(values);
            }
            for p in &others {
                out.push(distributed(name, p, present)?);
            }
            cost::rejoin(out).unwrap_or_else(empty)
        }
        G::Filter { expr, inner } if reads_row(expr) => G::Filter {
            expr: expr.clone(),
            inner: rec(inner)?,
        },
        G::Extend {
            inner,
            variable,
            expression,
        } if reads_row(expression) => G::Extend {
            inner: rec(inner)?,
            variable: variable.clone(),
            expression: expression.clone(),
        },
        G::LeftJoin {
            left,
            right,
            expression,
        } if expression.as_ref().is_none_or(reads_row) => G::LeftJoin {
            left: rec(left)?,
            right: Box::new(distributed(name, right, present || needs_triple(left))?),
            expression: expression.clone(),
        },
        G::Minus { left, right } => G::Minus {
            left: rec(left)?,
            right: Box::new(distributed(name, right, present || needs_triple(left))?),
        },
        G::Union { left, right } => G::Union {
            left: rec(left)?,
            right: rec(right)?,
        },
        G::Project { inner, variables } => G::Project {
            inner: rec(inner)?,
            variables: variables.clone(),
        },
        G::Distinct { inner } => G::Distinct { inner: rec(inner)? },
        G::Reduced { inner } => G::Reduced { inner: rec(inner)? },
        G::OrderBy { inner, expression }
            if expression.iter().all(|e| match e {
                OrderExpression::Asc(e) | OrderExpression::Desc(e) => reads_row(e),
            }) =>
        {
            G::OrderBy {
                inner: rec(inner)?,
                expression: expression.clone(),
            }
        }
        G::Slice {
            inner,
            start,
            length,
        } => G::Slice {
            inner: rec(inner)?,
            start: *start,
            length: *length,
        },
        G::Group {
            inner,
            variables,
            aggregates,
        } if aggregates.iter().all(|(_, a)| match a {
            AggregateExpression::CountSolutions { .. } => true,
            AggregateExpression::FunctionCall { expr, .. } => reads_row(expr),
        }) =>
        {
            let groups = G::Group {
                inner: rec(inner)?,
                variables: variables.clone(),
                aggregates: aggregates.clone(),
            };
            if present || !variables.is_empty() {
                groups
            } else {
                // One row whatever the graph holds, but none for a graph that is not there.
                G::Join {
                    left: Box::new(graph(empty())),
                    right: Box::new(groups),
                }
            }
        }
        _ => return None,
    })
}

/// Whether `p` gives rows only where a triple matches.
fn needs_triple(p: &G) -> bool {
    match p {
        G::Bgp { patterns } => !patterns.is_empty(),
        G::Join { left, right } => needs_triple(left) || needs_triple(right),
        G::Union { left, right } => needs_triple(left) && needs_triple(right),
        G::LeftJoin { left: inner, .. }
        | G::Minus { left: inner, .. }
        | G::Filter { inner, .. }
        | G::Extend { inner, .. }
        | G::Project { inner, .. }
        | G::Distinct { inner }
        | G::Reduced { inner }
        | G::OrderBy { inner, .. }
        | G::Slice { inner, .. } => needs_triple(inner),
        _ => false,
    }
}

/// `GRAPH ?name { p }` with the tests and `BIND`s over the group `p` outside, as far as they
/// don't read `?name`, which has no value inside.
fn tests_out(name: Variable, p: G) -> G {
    let free = |e: &Expression| {
        let mut read = HashSet::new();
        expression_variables(e, &mut read) && !read.contains(&name)
    };
    match p {
        G::Filter { expr, inner } if free(&expr) => G::Filter {
            expr,
            inner: Box::new(tests_out(name, *inner)),
        },
        G::Extend {
            inner,
            variable,
            expression,
        } if variable != name && free(&expression) => G::Extend {
            inner: Box::new(tests_out(name, *inner)),
            variable,
            expression,
        },
        p => G::Graph {
            name: name.into(),
            inner: Box::new(p),
        },
    }
}
