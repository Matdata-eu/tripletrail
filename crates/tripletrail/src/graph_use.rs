//! Which graphs a query's patterns name: whether it has a `GRAPH` at all, and whether it names
//! a given graph as a constant (in `GRAPH`, `VALUES` or an expression). Walked with a stack of
//! its own, without printing the query.

use spargebra::algebra::{AggregateExpression, Expression, GraphPattern, OrderExpression};
use spargebra::term::{GroundTerm, NamedNode, NamedNodePattern};

/// What [`graph_use`] found.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GraphUse {
    /// A `GRAPH` pattern, with a constant or a variable.
    pub graph: bool,
    /// The IRI asked for, as the name of a `GRAPH` or as a constant of `VALUES` or of an
    /// expression (a value a `GRAPH ?g` may then be bound to).
    pub names: bool,
    /// A `SERVICE`.
    pub service: bool,
    /// An `EXISTS`.
    pub exists: bool,
}

enum Node<'a> {
    Pattern(&'a GraphPattern),
    Expression(&'a Expression),
}

/// What `pattern` (with its sub-selects and `EXISTS` patterns) does with graphs, and whether it
/// names `iri`.
pub(crate) fn graph_use(pattern: &GraphPattern, iri: &str) -> GraphUse {
    walk(Node::Pattern(pattern), iri)
}

/// The IRIs that `query` names in its `GRAPH` patterns, those of sub-selects and `EXISTS` too.
pub fn graphs_named(query: &spargebra::Query) -> Vec<NamedNode> {
    let mut names = Vec::new();
    let (spargebra::Query::Select { pattern, .. }
    | spargebra::Query::Construct { pattern, .. }
    | spargebra::Query::Describe { pattern, .. }
    | spargebra::Query::Ask { pattern, .. }) = query;
    walk_with(Node::Pattern(pattern), "", &mut |n| names.push(n.clone()));
    names
}

/// Whether `e` has an `EXISTS` anywhere.
pub(crate) fn has_exists(e: &Expression) -> bool {
    walk(Node::Expression(e), "").exists
}

fn walk(from: Node<'_>, iri: &str) -> GraphUse {
    walk_with(from, iri, &mut |_| ())
}

/// As [`walk`], telling `named` each IRI that a `GRAPH` names.
fn walk_with(from: Node<'_>, iri: &str, named: &mut dyn FnMut(&NamedNode)) -> GraphUse {
    let mut found = GraphUse::default();
    let mut todo = vec![from];
    while let Some(node) = todo.pop() {
        match node {
            Node::Pattern(p) => match p {
                GraphPattern::Graph { name, inner } => {
                    found.graph = true;
                    if let NamedNodePattern::NamedNode(n) = name {
                        found.names |= n.as_str() == iri;
                        named(n);
                    }
                    todo.push(Node::Pattern(inner));
                }
                GraphPattern::Values { bindings, .. } => {
                    if bindings
                        .iter()
                        .flatten()
                        .flatten()
                        .any(|t| matches!(t, GroundTerm::NamedNode(n) if n.as_str() == iri))
                    {
                        found.names = true;
                    }
                }
                GraphPattern::Bgp { .. } | GraphPattern::Path { .. } => {}
                GraphPattern::Join { left, right }
                | GraphPattern::Union { left, right }
                | GraphPattern::Minus { left, right }
                | GraphPattern::Lateral { left, right } => {
                    todo.push(Node::Pattern(left));
                    todo.push(Node::Pattern(right));
                }
                GraphPattern::LeftJoin {
                    left,
                    right,
                    expression,
                } => {
                    todo.push(Node::Pattern(left));
                    todo.push(Node::Pattern(right));
                    if let Some(e) = expression {
                        todo.push(Node::Expression(e));
                    }
                }
                GraphPattern::Filter { expr, inner } => {
                    todo.push(Node::Expression(expr));
                    todo.push(Node::Pattern(inner));
                }
                GraphPattern::Extend {
                    inner, expression, ..
                } => {
                    todo.push(Node::Expression(expression));
                    todo.push(Node::Pattern(inner));
                }
                GraphPattern::OrderBy { inner, expression } => {
                    todo.push(Node::Pattern(inner));
                    for e in expression {
                        let (OrderExpression::Asc(e) | OrderExpression::Desc(e)) = e;
                        todo.push(Node::Expression(e));
                    }
                }
                GraphPattern::Group {
                    inner, aggregates, ..
                } => {
                    todo.push(Node::Pattern(inner));
                    for (_, a) in aggregates {
                        if let AggregateExpression::FunctionCall { expr, .. } = a {
                            todo.push(Node::Expression(expr));
                        }
                    }
                }
                GraphPattern::Project { inner, .. }
                | GraphPattern::Distinct { inner }
                | GraphPattern::Reduced { inner }
                | GraphPattern::Slice { inner, .. } => todo.push(Node::Pattern(inner)),
                GraphPattern::Service { inner, .. } => {
                    found.service = true;
                    todo.push(Node::Pattern(inner));
                }
            },
            Node::Expression(e) => match e {
                Expression::NamedNode(n) => {
                    if n.as_str() == iri {
                        found.names = true;
                    }
                }
                Expression::Literal(_) | Expression::Variable(_) | Expression::Bound(_) => {}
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
                    todo.push(Node::Expression(a));
                    todo.push(Node::Expression(b));
                }
                Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
                    todo.push(Node::Expression(a));
                }
                Expression::In(a, list) => {
                    todo.push(Node::Expression(a));
                    todo.extend(list.iter().map(Node::Expression));
                }
                Expression::Exists(p) => {
                    found.exists = true;
                    todo.push(Node::Pattern(p));
                }
                Expression::If(a, b, c) => {
                    todo.push(Node::Expression(a));
                    todo.push(Node::Expression(b));
                    todo.push(Node::Expression(c));
                }
                Expression::Coalesce(args) | Expression::FunctionCall(_, args) => {
                    todo.extend(args.iter().map(Node::Expression));
                }
                #[allow(unreachable_patterns, reason = "spargebra's features add variants")]
                _ => {}
            },
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(q: &str) -> GraphUse {
        let q = spargebra::SparqlParser::new().parse_query(q).unwrap();
        let spargebra::Query::Select { pattern, .. } = &q else {
            panic!("not a SELECT")
        };
        graph_use(pattern, "urn:x")
    }

    #[test]
    fn finds_graphs_and_the_name() {
        let none = GraphUse::default();
        assert_eq!(of("SELECT * { ?s ?p <urn:x> }"), none);
        assert_eq!(
            of("SELECT * { GRAPH ?g { ?s ?p ?o } }"),
            GraphUse {
                graph: true,
                names: false,
                ..none
            }
        );
        assert_eq!(
            of("SELECT * { ?a ?b ?c FILTER EXISTS { GRAPH <urn:x> { ?s ?p ?o } } }"),
            GraphUse {
                graph: true,
                names: true,
                exists: true,
                ..none
            }
        );
        assert_eq!(
            of("SELECT * { VALUES ?g { <urn:x> } GRAPH ?g { ?s ?p ?o } }"),
            GraphUse {
                graph: true,
                names: true,
                ..none
            }
        );
        assert_eq!(
            of("SELECT * { { SELECT ?g { BIND(<urn:x> AS ?g) } } GRAPH ?g { ?s ?p ?o } }"),
            GraphUse {
                graph: true,
                names: true,
                ..none
            }
        );
    }
}
