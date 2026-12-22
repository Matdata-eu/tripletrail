//! Prepared queries (#186): parsed once, run with new values for their variables.

use tripletrail::oxigraph::model::{NamedNode, Term};
use tripletrail::oxigraph::sparql::{QueryResults, Variable};
use tripletrail::{Engine, QueryOptions};

fn engine() -> Engine {
    let e = Engine::new_tripletrail();
    e.update(
        r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
           PREFIX ex: <http://e/>
           INSERT DATA {
             ex:area geo:hasGeometry ex:areaG .
             ex:areaG geo:asWKT "POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))"^^geo:wktLiteral .
             ex:a ex:name "A" ; geo:hasGeometry ex:aG . ex:aG geo:asWKT "POINT(5 5)"^^geo:wktLiteral .
             ex:b ex:name "B" ; geo:hasGeometry ex:bG . ex:bG geo:asWKT "POINT(50 5)"^^geo:wktLiteral .
           }"#,
    )
    .unwrap();
    e
}

fn bind(v: &str, iri: &str) -> QueryOptions {
    QueryOptions {
        substitutions: vec![(
            Variable::new(v).unwrap(),
            Term::from(NamedNode::new(iri).unwrap()),
        )],
        ..Default::default()
    }
}

fn names(r: QueryResults<'static>) -> Vec<String> {
    let QueryResults::Solutions(s) = r else {
        panic!()
    };
    let mut v: Vec<String> = s
        .map(|s| s.unwrap().get("n").unwrap().to_string())
        .collect();
    v.sort();
    v
}

#[test]
fn a_prepared_query_runs_with_new_values() {
    let e = engine();
    let q = e
        .prepare_query("SELECT ?s ?n WHERE { ?s <http://e/name> ?n }", None)
        .unwrap();
    assert_eq!(
        q.variables(),
        [Variable::new("s").unwrap(), Variable::new("n").unwrap()]
    );
    assert_eq!(
        names(e.query_prepared(&q, bind("s", "http://e/a")).unwrap()),
        ["\"A\""]
    );
    assert_eq!(
        names(e.query_prepared(&q, bind("s", "http://e/b")).unwrap()),
        ["\"B\""]
    );
    assert_eq!(
        names(e.query_prepared(&q, QueryOptions::default()).unwrap()),
        ["\"A\"", "\"B\""]
    );
    // A variable the query does not have can't be bound.
    assert!(e.query_prepared(&q, bind("x", "http://e/a")).is_err());
}

#[test]
fn a_prepared_spatial_query_keeps_the_rewrite() {
    let e = engine();
    let q = e
        .prepare_query(
            "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
             SELECT ?n ?area WHERE { ?f <http://e/name> ?n ; geo:sfWithin ?area }",
            None,
        )
        .unwrap();
    assert_eq!(
        names(e.query_prepared(&q, bind("area", "http://e/area")).unwrap()),
        ["\"A\""]
    );
    assert_eq!(
        names(e.query_prepared(&q, bind("area", "http://e/b")).unwrap()),
        ["\"B\""]
    );
}

#[test]
fn prepare_reads_the_base_iri_and_refuses_bad_queries() {
    let e = engine();
    let q = e
        .prepare_query("SELECT ?n WHERE { <a> <name> ?n }", Some("http://e/"))
        .unwrap();
    assert_eq!(
        names(e.query_prepared(&q, QueryOptions::default()).unwrap()),
        ["\"A\""]
    );
    assert!(e.prepare_query("SELECT WHERE {", None).is_err());
}

/// A value may go to any variable of the query (#1522), selected or not: in an aggregate's
/// query, an OPTIONAL's FILTER, a VALUES or a CONSTRUCT template. A sub-select that does not
/// select the variable has one of its own by that name.
#[test]
fn any_variable_of_the_query_takes_a_value() {
    let e = engine();
    let one = |q: &str, v: &str, iri: &str| -> Vec<String> {
        let QueryResults::Solutions(s) = e.query_with_options(q, bind(v, iri)).unwrap() else {
            panic!("{q}")
        };
        let mut rows: Vec<String> = s
            .map(|s| {
                s.unwrap()
                    .iter()
                    .map(|(v, t)| format!("{v}={t}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        rows.sort();
        rows
    };
    let n = |k: i64| format!("?n=\"{k}\"^^<http://www.w3.org/2001/XMLSchema#integer>");
    assert_eq!(
        one(
            "SELECT (COUNT(*) AS ?n) WHERE { ?s <http://e/name> ?name }",
            "s",
            "http://e/a"
        ),
        [n(1)]
    );
    assert_eq!(
        one(
            "SELECT ?s ?name WHERE { ?s <http://e/name> ?name OPTIONAL { ?s ?p ?o FILTER(?o = ?x) } \
             FILTER(BOUND(?x)) }",
            "x",
            "http://e/aG"
        ),
        [
            "?s=<http://e/a> ?name=\"A\"".to_owned(),
            "?s=<http://e/b> ?name=\"B\"".to_owned()
        ]
    );
    assert_eq!(
        one(
            "SELECT ?s WHERE { VALUES ?s { <http://e/a> <http://e/b> } }",
            "s",
            "http://e/b"
        ),
        ["?s=<http://e/b>"]
    );
    // The sub-select's ?s is its own: the outer ?s takes the value.
    assert_eq!(
        one(
            "SELECT (COUNT(*) AS ?n) WHERE { ?s <http://e/name> ?a \
             { SELECT (COUNT(?s) AS ?all) WHERE { ?s <http://e/name> ?b } } }",
            "s",
            "http://e/b"
        ),
        [n(1)]
    );
    let QueryResults::Graph(triples) = e
        .query_with_options(
            "CONSTRUCT { ?s <http://e/seen> true } WHERE { ?s <http://e/name> ?n }",
            bind("s", "http://e/a"),
        )
        .unwrap()
    else {
        panic!()
    };
    let triples: Vec<String> = triples.map(|t| t.unwrap().to_string()).collect();
    assert_eq!(
        triples,
        ["<http://e/a> <http://e/seen> \"true\"^^<http://www.w3.org/2001/XMLSchema#boolean>"]
    );
    // A value given to a GROUP BY key groups as the value written in: no match, no group.
    let none: Vec<String> = Vec::new();
    for (q, one_row) in [
        (
            "SELECT ?s (COUNT(*) AS ?n) WHERE { ?s <http://e/name> ?o } GROUP BY ?s",
            vec![format!("?s=<http://e/a> {}", n(1))],
        ),
        (
            "SELECT (COUNT(*) AS ?n) WHERE { ?s <http://e/name> ?o } GROUP BY ?s",
            vec![n(1)],
        ),
        (
            "SELECT ?s WHERE { ?s <http://e/name> ?o } GROUP BY ?s",
            vec!["?s=<http://e/a>".to_owned()],
        ),
        (
            "SELECT (1 AS ?one) WHERE { ?s <http://e/name> ?o } GROUP BY ?s",
            vec!["?one=\"1\"^^<http://www.w3.org/2001/XMLSchema#integer>".to_owned()],
        ),
    ] {
        assert_eq!(one(q, "s", "http://e/none"), none, "{q}");
        assert_eq!(one(q, "s", "http://e/a"), one_row, "{q}");
    }
}
