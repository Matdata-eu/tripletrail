//! `GRAPH ?g` in a store of more named graphs than the id executor reads one by one, with the
//! rows before it naming the graphs (#1708): only those are read, on ids.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use std::fmt::Write;
use tripletrail::Engine;

/// 300 small graphs, and two that hold the same pattern.
fn engine() -> Engine {
    let mut data = String::new();
    for i in 0..300 {
        writeln!(data, "<urn:e{i}> <urn:note> <urn:x> <urn:small{i}> .").unwrap();
    }
    for (g, s) in [("g0", "a"), ("g0", "b"), ("g1", "a"), ("g1", "c")] {
        writeln!(data, "<urn:{s}> <urn:p> <urn:o{s}> <urn:{g}> .").unwrap();
        writeln!(data, "<urn:{s}> <urn:q> <urn:{g}> <urn:{g}> .").unwrap();
    }
    writeln!(data, "<urn:a> <urn:p> <urn:oa> .").unwrap();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::NQuads, data.as_bytes()).unwrap();
    engine
}

fn rows(engine: &Engine, query: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = engine.query(query).unwrap() else {
        panic!()
    };
    let mut rows: Vec<String> = s
        .map(|row| {
            let row = row.unwrap();
            let mut cells: Vec<String> = row.iter().map(|(v, t)| format!("{v}={t}")).collect();
            cells.sort();
            cells.join(" ")
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn only_the_graphs_of_the_rows_are_read() {
    let engine = engine();
    for (query, ids) in [
        (
            "VALUES ?g { <urn:g0> <urn:g1> } GRAPH ?g { ?s <urn:p> ?o }",
            true,
        ),
        // Beside other values, some paired with one graph only.
        (
            "VALUES (?s ?g) { (<urn:a> <urn:g0>) (<urn:c> <urn:g1>) (<urn:b> <urn:g1>) }
             GRAPH ?g { ?s ?p ?o }",
            true,
        ),
        (
            "VALUES ?o { <urn:oa> <urn:oc> } VALUES ?p { <urn:p> } VALUES ?g { <urn:g0> <urn:g1> }
             GRAPH ?g { ?s ?p ?o }",
            true,
        ),
        // The names of the graphs written last.
        (
            "GRAPH ?g { ?s <urn:p> ?o } VALUES ?g { <urn:g0> <urn:g1> }",
            true,
        ),
        // A graph that is not there, one the store has no name for, and a value that is no graph.
        (
            "VALUES ?g { <urn:g1> <urn:oa> <urn:unknown> 1 } GRAPH ?g { ?s <urn:p> ?o }",
            true,
        ),
        // The pattern reads the variable as well.
        (
            "VALUES ?g { <urn:g0> <urn:g1> } GRAPH ?g { ?s <urn:q> ?g }",
            true,
        ),
        (
            "VALUES ?g { <urn:g0> <urn:g1> } GRAPH ?g { ?s <urn:p> ?o OPTIONAL { ?o <urn:q> ?x } }",
            true,
        ),
        // The graphs come from the data.
        (
            "GRAPH <urn:g0> { <urn:a> <urn:q> ?g } GRAPH ?g { ?s <urn:p> ?o }",
            true,
        ),
        // One row leaves the graph open: every graph is read, by the evaluator.
        (
            "VALUES (?s ?g) { (<urn:a> UNDEF) (<urn:c> <urn:g1>) } GRAPH ?g { ?s ?p ?o }",
            false,
        ),
    ] {
        let select = format!("SELECT * {{ {query} }}");
        let expected = rows(&engine, &format!("#pragma tt.executor spareval\n{select}"));
        assert!(!expected.is_empty(), "{query}");
        assert_eq!(rows(&engine, &select), expected, "{query}");
        let explained = engine.explain(&select).unwrap();
        assert_eq!(
            explained.contains(r#""executor":"ids""#),
            ids,
            "{query}: {explained}"
        );
    }
}

#[test]
fn a_write_shows_up_at_once() {
    let engine = engine();
    let query =
        "SELECT ?g { VALUES ?g { <urn:g0> <urn:g1> <urn:new> } GRAPH ?g { <urn:a> <urn:p> ?o } }";
    assert_eq!(rows(&engine, query), ["?g=<urn:g0>", "?g=<urn:g1>"]);
    engine
        .update("INSERT DATA { GRAPH <urn:new> { <urn:a> <urn:p> <urn:oa> } }")
        .unwrap();
    assert_eq!(
        rows(&engine, query),
        ["?g=<urn:g0>", "?g=<urn:g1>", "?g=<urn:new>"]
    );
    engine.update("CLEAR GRAPH <urn:g1>").unwrap();
    assert_eq!(rows(&engine, query), ["?g=<urn:g0>", "?g=<urn:new>"]);
}
