//! A spatial join in a sub-select of a built-in service keeps its rows wherever the sub-select
//! is read (#2524): the rewrite puts the pairs of the join in a table, which the service must
//! find on another thread and after the query was prepared.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use std::fmt::Write;
use tripletrail::Engine;

const PREFIXES: &str = "PREFIX ex: <http://example.com/> \
    PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
    PREFIX geof: <http://www.opengis.net/def/function/geosparql/> \
    PREFIX pgr: <http://w3id.org/tripletrail/pgr#> PREFIX tt: <http://w3id.org/tripletrail/fn#> \
    PREFIX win: <http://w3id.org/tripletrail/window#> ";

/// Links along the rows of a grid, and a point on every seventh node.
fn engine() -> Engine {
    let mut data = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..2000 {
        let (x, y) = (i % 45, i / 45);
        writeln!(
            data,
            "ex:e{i} ex:from ex:n{x}_{y} ; ex:to ex:n{}_{y} ; \
             geo:asWKT \"LINESTRING({x} {y},{} {y})\"^^geo:wktLiteral .",
            x + 1,
            x + 1
        )
        .unwrap();
        if i % 7 == 0 {
            writeln!(
                data,
                "ex:s{i} a ex:Stop ; geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ."
            )
            .unwrap();
        }
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    e
}

/// The links joined with the stops they touch.
const JOIN: &str = "?id ex:from ?source ; ex:to ?target ; geo:asWKT ?g . \
    ?s a ex:Stop ; geo:asWKT ?h FILTER(geof:sfIntersects(?g, ?h))";

/// How many rows of `query` bind `var`.
fn bound(e: &Engine, query: &str, var: &str) -> usize {
    let QueryResults::Solutions(solutions) = e.query(&format!("{PREFIXES}{query}")).unwrap() else {
        panic!("not a SELECT")
    };
    solutions
        .filter(|s| s.as_ref().unwrap().get(var).is_some())
        .count()
}

#[test]
fn in_a_branch_of_an_edge_query() {
    let e = engine();
    let edges = format!("{{ {JOIN} }} UNION {{ ?id ex:from ?target ; ex:to ?source }}");
    let alone = bound(
        &e,
        &format!("SELECT ?id ?source ?target {{ {edges} }}"),
        "id",
    );
    assert!(alone > 2000);
    bound(
        &e,
        &format!(
            "SELECT * {{ SERVICE <http://w3id.org/tripletrail/pgr> {{ \
             [] tt:function pgr:pgr_connectedComponents ; tt:node ?n ; tt:component ?c . \
             {{ SELECT ?id ?source ?target {{ {edges} }} }} }} }}"
        ),
        "n",
    );
    assert_eq!(e.last_routing_stats().build.rows, alone);
}

#[test]
fn in_a_service_called_while_results_are_read() {
    let e = engine();
    let alone = bound(&e, &format!("SELECT ?id ?s {{ {JOIN} }}"), "id");
    assert!(alone > 0);
    let rows = bound(
        &e,
        &format!(
            "SELECT * {{ {{ ?first a ex:Stop }} UNION {{ \
             SERVICE <http://w3id.org/tripletrail/window> {{ [] win:rowNumber ?r . \
             {{ SELECT ?id ?s {{ {JOIN} }} }} }} }} }}"
        ),
        "r",
    );
    assert_eq!(rows, alone);
}
