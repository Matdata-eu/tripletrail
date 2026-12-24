//! A query `FROM` one graph, read as the same query with `GRAPH` (#1707). One graph holds each
//! triple once, so there is nothing to merge, and the indexes and shortcuts that know `GRAPH
//! <g>` apply. A query on several graphs, or one this module is not sure of, keeps its dataset.

use crate::graph_use::{graph_use, has_exists};
use oxigraph::model::GraphName;
use oxigraph::sparql::QueryDataset;
use spargebra::Query;
use spargebra::algebra::{
    AggregateExpression, Expression, GraphPattern as P, OrderExpression, PropertyPathExpression,
};
use spargebra::term::{NamedNode, NamedNodePattern};

/// Takes the dataset out of `query` and puts its pattern in `GRAPH <g>`, when `dataset` (the
/// protocol's, which replaces the query's own `FROM`) is one named graph as the default graph
/// and the answers are sure to be the same. Gives whether it did: the caller then evaluates
/// the query without a dataset.
pub(crate) fn rewrite(query: &mut Query, dataset: Option<&QueryDataset>) -> bool {
    let (own, pattern) = match query {
        Query::Select {
            dataset, pattern, ..
        }
        | Query::Construct {
            dataset, pattern, ..
        }
        | Query::Ask {
            dataset, pattern, ..
        } => (dataset, pattern),
        // The description itself is read from the dataset too.
        Query::Describe { .. } => return false,
    };
    let graph = match (dataset, &*own) {
        (Some(d), _) => match d.default_graph_graphs() {
            Some([GraphName::NamedNode(g)]) => g.clone(),
            _ => return false,
        },
        (None, Some(d)) => match d.default.as_slice() {
            [g] => g.clone(),
            _ => return false,
        },
        (None, None) => return false,
    };
    let used = graph_use(pattern, "");
    // `GRAPH` reads the named graphs of the dataset (none without `FROM NAMED`), and a
    // service is given the dataset.
    if used.graph || used.service || crate::text::calls_search(pattern) {
        return false;
    }
    if !needs_a_triple(inside(pattern)) {
        return false;
    }
    put_inside(pattern, graph);
    *own = None;
    true
}

/// The part of a query's pattern that a user would write in `GRAPH <g> { … }`: below the
/// projection, the order, the groups and what is computed from them, where the rewrites that
/// follow look for it. An `EXISTS` reads the graph as well, so an expression with one stays in.
fn below(pattern: &P) -> bool {
    let plain = |e: &Expression| !has_exists(e);
    match pattern {
        P::Project { .. } | P::Distinct { .. } | P::Reduced { .. } | P::Slice { .. } => true,
        P::OrderBy { expression, .. } => expression.iter().all(|e| {
            let (OrderExpression::Asc(e) | OrderExpression::Desc(e)) = e;
            plain(e)
        }),
        P::Group { aggregates, .. } => aggregates.iter().all(|(_, a)| match a {
            AggregateExpression::CountSolutions { .. } => true,
            AggregateExpression::FunctionCall { expr, .. } => plain(expr),
        }),
        P::Extend { expression, .. } => plain(expression),
        // `HAVING`; a filter of the pattern itself belongs in the graph.
        P::Filter { expr, inner } => plain(expr) && groups(inner),
        _ => false,
    }
}

/// Whether a `HAVING` filters `pattern`: groups, or what is computed from them.
fn groups(pattern: &P) -> bool {
    match pattern {
        P::Group { .. } => true,
        P::Extend { inner, .. } | P::Filter { inner, .. } => groups(inner),
        _ => false,
    }
}

fn inside(mut pattern: &P) -> &P {
    while below(pattern) {
        match pattern {
            P::Project { inner, .. }
            | P::Distinct { inner }
            | P::Reduced { inner }
            | P::Slice { inner, .. }
            | P::OrderBy { inner, .. }
            | P::Group { inner, .. }
            | P::Extend { inner, .. }
            | P::Filter { inner, .. } => pattern = inner,
            _ => break,
        }
    }
    pattern
}

fn put_inside(pattern: &mut P, graph: NamedNode) {
    if below(pattern) {
        match pattern {
            P::Project { inner, .. }
            | P::Distinct { inner }
            | P::Reduced { inner }
            | P::Slice { inner, .. }
            | P::OrderBy { inner, .. }
            | P::Group { inner, .. }
            | P::Extend { inner, .. }
            | P::Filter { inner, .. } => return put_inside(inner, graph),
            _ => {}
        }
    }
    let inner = std::mem::replace(
        pattern,
        P::Bgp {
            patterns: Vec::new(),
        },
    );
    *pattern = P::Graph {
        name: NamedNodePattern::NamedNode(graph),
        inner: Box::new(inner),
    };
}

/// Whether `pattern` has no solution on an empty graph. `GRAPH <g>` of a graph that is not
/// there has none, where `FROM <g>` still gives those that need no triple (`VALUES`, `BIND`,
/// an `OPTIONAL` alone, a count of nothing).
fn needs_a_triple(pattern: &P) -> bool {
    match pattern {
        P::Bgp { patterns } => !patterns.is_empty(),
        P::Path { path, .. } => takes_a_step(path),
        P::Join { left, right } | P::Lateral { left, right } => {
            needs_a_triple(left) || needs_a_triple(right)
        }
        P::Union { left, right } => needs_a_triple(left) && needs_a_triple(right),
        P::LeftJoin { left, .. } | P::Minus { left, .. } => needs_a_triple(left),
        P::Group {
            variables, inner, ..
        } => !variables.is_empty() && needs_a_triple(inner),
        P::Filter { inner, .. }
        | P::Extend { inner, .. }
        | P::OrderBy { inner, .. }
        | P::Project { inner, .. }
        | P::Distinct { inner }
        | P::Reduced { inner }
        | P::Slice { inner, .. } => needs_a_triple(inner),
        P::Values { .. } | P::Graph { .. } | P::Service { .. } => false,
    }
}

fn takes_a_step(path: &PropertyPathExpression) -> bool {
    use PropertyPathExpression as E;
    match path {
        E::NamedNode(_) | E::NegatedPropertySet(_) => true,
        E::Reverse(p) | E::OneOrMore(p) => takes_a_step(p),
        E::Sequence(a, b) => takes_a_step(a) || takes_a_step(b),
        E::Alternative(a, b) => takes_a_step(a) && takes_a_step(b),
        E::ZeroOrMore(_) | E::ZeroOrOne(_) => false,
        E::Bounded { path, min, .. } => *min > 0 && takes_a_step(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewritten(q: &str) -> Option<String> {
        let mut q = spargebra::SparqlParser::new().parse_query(q).unwrap();
        rewrite(&mut q, None).then(|| q.to_string())
    }

    /// The query `FROM <urn:g>` becomes the one written with `GRAPH`.
    fn same(from: &str, graph: &str) {
        let graph = spargebra::SparqlParser::new().parse_query(graph).unwrap();
        assert_eq!(rewritten(from), Some(graph.to_string()), "{from}");
    }

    #[test]
    fn one_graph_is_written_as_graph() {
        same(
            "SELECT ?s FROM <urn:g> { ?s <urn:p> ?o }",
            "SELECT ?s { GRAPH <urn:g> { ?s <urn:p> ?o } }",
        );
        same(
            "SELECT DISTINCT ?s FROM <urn:g> { ?s <urn:p> ?o FILTER(?o > 1) } ORDER BY ?s LIMIT 3",
            "SELECT DISTINCT ?s { GRAPH <urn:g> { ?s <urn:p> ?o FILTER(?o > 1) } } ORDER BY ?s LIMIT 3",
        );
        same(
            "ASK FROM <urn:g> { ?s <urn:p>+ ?o }",
            "ASK { GRAPH <urn:g> { ?s <urn:p>+ ?o } }",
        );
        same(
            "CONSTRUCT { ?o <urn:q> ?s } FROM <urn:g> { ?s <urn:p> ?o }",
            "CONSTRUCT { ?o <urn:q> ?s } { GRAPH <urn:g> { ?s <urn:p> ?o } }",
        );
    }

    #[test]
    fn what_may_differ_keeps_its_dataset() {
        for q in [
            // More or fewer graphs than one.
            "SELECT * { ?s ?p ?o }",
            "SELECT * FROM <urn:g> FROM <urn:h> { ?s ?p ?o }",
            "SELECT * FROM NAMED <urn:g> { ?s ?p ?o }",
            // The dataset is read otherwise.
            "SELECT * FROM <urn:g> { ?s ?p ?o GRAPH ?g { ?s ?q ?r } }",
            "SELECT * FROM <urn:g> { ?s ?p ?o FILTER EXISTS { GRAPH ?g { ?s ?q ?r } } }",
            "SELECT * FROM <urn:g> { ?s ?p ?o SERVICE <urn:s> { ?s ?q ?r } }",
            "DESCRIBE ?s FROM <urn:g> { ?s ?p ?o }",
            // Solutions without a triple, also when the graph is not there.
            "SELECT * FROM <urn:g> { VALUES ?s { 1 } }",
            "SELECT * FROM <urn:g> { OPTIONAL { ?s ?p ?o } }",
            "SELECT * FROM <urn:g> { { ?s ?p ?o } UNION { BIND(1 AS ?s) } }",
            "SELECT * FROM <urn:g> { VALUES ?z { 1 } { SELECT (COUNT(*) AS ?n) { ?s ?p ?o } } }",
            "SELECT * FROM <urn:g> { <urn:a> <urn:p>* ?o }",
        ] {
            assert_eq!(rewritten(q), None, "{q}");
        }
    }

    #[test]
    fn exists_stays_in_the_graph() {
        let q = "SELECT ?s (EXISTS { ?s <urn:q> ?x } AS ?e) FROM <urn:g> { ?s <urn:p> ?o }";
        let text = rewritten(q).unwrap();
        let graph = text.find("GRAPH").unwrap();
        assert!(graph < text.find("EXISTS").unwrap(), "{text}");
    }
}
