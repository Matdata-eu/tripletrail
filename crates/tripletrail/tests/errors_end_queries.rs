//! An error among the rows of a pattern ends the query, wherever the pattern stands: it is
//! never taken for the end of the rows (#2342).

use oxigraph::io::RdfFormat;
use oxigraph::sparql::{CancellationToken, QueryResults};
use std::time::Duration;
use tripletrail::Engine;

fn engine(n: usize) -> Engine {
    let data: String = (0..n)
        .map(|i| format!("<urn:s{i}> <urn:val> {i} .\n"))
        .collect();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    engine
}

fn rows(engine: &Engine, query: &str) -> Result<Vec<String>, String> {
    match engine.query(query).map_err(|e| e.to_string())? {
        QueryResults::Solutions(rows) => rows
            .map(|r| r.map(|r| format!("{:?}", r.values())))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string()),
        QueryResults::Boolean(b) => Ok(vec![b.to_string()]),
        QueryResults::Graph(triples) => triples
            .map(|t| t.map(|t| t.to_string()))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string()),
    }
}

/// Both executors.
fn each(query: &str) -> [String; 2] {
    [
        query.to_owned(),
        format!("#pragma tt.executor spareval\n{query}"),
    ]
}

/// Sorts the pairs by a text: far past a limit of 64 KiB.
const LARGE: &str = "{ SELECT ?a ?b { ?a <urn:val> ?x . ?b <urn:val> ?y } \
                     ORDER BY (CONCAT(STR(?a), STR(?b))) OFFSET 0 }";

#[test]
fn the_memory_limit_ends_a_query_wherever_it_is_met() {
    let engine = engine(60);
    let small = engine.with_query_memory(64 << 10);
    let pairs = "?a <urn:val> ?x . ?b <urn:val> ?y";
    for q in [
        format!("SELECT ?a ?b {{ {pairs} }} ORDER BY (CONCAT(STR(?a), STR(?b))) OFFSET 1"),
        format!(
            "SELECT ?k (COUNT(*) AS ?n) {{ {pairs} BIND(?x * 100 + ?y AS ?k) }} GROUP BY ?k OFFSET 10"
        ),
        format!(
            "SELECT DISTINCT ?k {{ {pairs} BIND(CONCAT(STR(?a), STR(?b)) AS ?k) }} OFFSET 3500"
        ),
        format!("SELECT (COUNT(*) AS ?n) {{ SELECT ?a ?b {LARGE} OFFSET 100 }}"),
        format!("ASK {{ SELECT ?a ?b {LARGE} OFFSET 100 }}"),
        format!("CONSTRUCT {{ ?a <urn:p> ?b }} {LARGE} OFFSET 100"),
        format!("SELECT ?s {{ ?s <urn:val> 1 FILTER EXISTS {LARGE} }}"),
        format!("SELECT ?s {{ ?s <urn:val> 1 FILTER NOT EXISTS {LARGE} }}"),
        format!("SELECT ?s ?e {{ ?s <urn:val> 1 BIND(EXISTS {LARGE} AS ?e) }}"),
        format!(
            "SELECT ?s {{ ?s <urn:val> 1 MINUS {} }}",
            LARGE.replace("?a", "?s")
        ),
        format!("SELECT ?s {{ ?s <urn:val> 1 OPTIONAL {LARGE} }} OFFSET 1"),
    ] {
        for q in each(&q) {
            let error = rows(&small, &q).expect_err(&q);
            assert!(error.contains("more memory than its limit"), "{q}: {error}");
            rows(&engine, &q).expect(&q);
        }
    }
}

#[test]
fn the_timeout_ends_a_query_with_an_offset() {
    let engine = engine(3000);
    for q in [
        "SELECT ?x ?y { ?a <urn:val> ?x . ?b <urn:val> ?y . ?c <urn:val> ?z } \
         ORDER BY DESC(?x * ?y + ?z) ?x LIMIT 100 OFFSET 100",
        "SELECT (COUNT(*) AS ?n) { SELECT ?x ?y { ?a <urn:val> ?x . ?b <urn:val> ?y . \
         ?c <urn:val> ?z } OFFSET 26000000000 }",
    ] {
        for q in each(q) {
            let token = CancellationToken::new();
            let limited = engine.with_cancellation_token(token.clone());
            let timer = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                token.cancel();
            });
            let error = rows(&limited, &q).expect_err(&q);
            assert!(error.contains("cancelled"), "{q}: {error}");
            timer.join().unwrap();
        }
    }
}

/// An error that is no limit, of a service that cannot be asked.
#[test]
fn any_other_error_ends_a_query_too() {
    let engine = engine(3);
    let failing = "{ SERVICE <urn:nowhere> { ?s ?p ?o } }";
    for q in [
        format!("SELECT ?s {{ ?s <urn:val> 1 MINUS {failing} }}"),
        format!("SELECT ?s {{ ?s <urn:val> 1 MINUS {{ ?z <urn:val> 2 {failing} }} }}"),
        format!("SELECT ?s {{ ?s <urn:val> 1 FILTER EXISTS {failing} }}"),
        format!("SELECT ?s {{ ?s <urn:val> 1 FILTER NOT EXISTS {failing} }}"),
        format!("SELECT ?s {{ ?s <urn:val> 1 {failing} }} OFFSET 1"),
    ] {
        for q in each(&q) {
            assert!(rows(&engine, &q).is_err(), "{q}");
            let silent = q.replace("SERVICE", "SERVICE SILENT");
            rows(&engine, &silent).expect(&silent);
        }
    }
}

#[test]
fn an_update_that_meets_a_limit_writes_nothing() {
    let engine = engine(60);
    let small = engine.with_query_memory(64 << 10);
    for pattern in [
        format!("{{ SELECT (COUNT(*) AS ?n) {{ SELECT ?a ?b {LARGE} OFFSET 100 }} }}"),
        format!("BIND(1 AS ?n) FILTER NOT EXISTS {LARGE}"),
    ] {
        let update = format!("INSERT {{ <urn:res> <urn:n> ?n }} WHERE {{ {pattern} }}");
        let error = small.update(&update).expect_err(&update).to_string();
        assert!(error.contains("more memory than its limit"), "{error}");
    }
    assert_eq!(rows(&engine, "ASK { <urn:res> ?p ?o }").unwrap(), ["false"]);
}

#[test]
fn offset_skips_as_many_rows() {
    let engine = engine(10);
    for (offset, left) in [(0, 10), (1, 9), (9, 1), (10, 0), (11, 0)] {
        for q in each(&format!("SELECT ?s {{ ?s <urn:val> ?o }} OFFSET {offset}")) {
            assert_eq!(rows(&engine, &q).unwrap().len(), left, "{q}");
        }
    }
}
