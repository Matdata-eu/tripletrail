//! The rows that the `pgr:`, `path:`, `win:` and `st:` SERVICEs collect from their sub-selects
//! count against the query memory (enterprise #279). A test file of its own: it relies on the
//! process having no limit of its own.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const SMALL: usize = 4 << 20;

/// Pairs of 400 resources, 160,000 rows, that no operator has to hold.
const MANY: &str = "?s <urn:n> ?a . ?o <urn:n> ?b";
/// 400 rows.
const FEW: &str = "?s <urn:n> ?a . ?o <urn:n> ?a";

fn engine() -> Engine {
    let e = Engine::new_tripletrail();
    let nt: String = (0..400)
        .map(|i| {
            format!("<urn:x{i}> <urn:n> \"{i}\"^^<http://www.w3.org/2001/XMLSchema#integer> .\n")
        })
        .collect();
    e.load(RdfFormat::NTriples, nt.as_bytes()).unwrap();
    e
}

fn rows(engine: &Engine, query: &str) -> Result<usize, String> {
    let QueryResults::Solutions(solutions) = engine.query(query).map_err(|e| e.to_string())? else {
        panic!()
    };
    solutions
        .map(|s| s.map_err(|e| e.to_string()))
        .try_fold(0, |n, s| s.map(|_| n + 1))
}

/// `query` with many rows is refused under a small limit, and answered with few, or without one.
fn counts(query: impl Fn(&str) -> String) {
    let engine = engine();
    let small = engine.with_query_memory(SMALL);
    let error = rows(&small, &query(MANY)).expect_err(&query(MANY));
    assert!(error.contains("more memory than its limit"), "{error}");
    assert!(error.contains("rows of the sub-select"), "{error}");
    rows(&small, &query(FEW)).unwrap();
    rows(&engine, &query(MANY)).unwrap();
}

#[test]
fn window_rows() {
    counts(|rows| {
        format!(
            "PREFIX win: <http://w3id.org/tripletrail/window#> SELECT (COUNT(*) AS ?n) {{
               SERVICE <http://w3id.org/tripletrail/window> {{
                 {{ SELECT ?s ?o {{ {rows} }} }} [] win:rowNumber ?r }} }}"
        )
    });
}

#[test]
fn st_rows() {
    counts(|rows| {
        format!(
            "PREFIX st: <http://w3id.org/tripletrail/st#> SELECT (COUNT(*) AS ?n) {{
               SERVICE <http://w3id.org/tripletrail/st> {{ [] st:function st:ST_Dump ; st:geom ?part .
                 {{ SELECT ?s ?o (\"POINT (1 2)\" AS ?geom) {{ {rows} }} }} }} }}"
        )
    });
}

#[test]
fn path_edges() {
    counts(|rows| {
        format!(
            "PREFIX path: <http://w3id.org/tripletrail/path#> SELECT * {{
               SERVICE <http://w3id.org/tripletrail/path> {{
                 {{ SELECT ?s ?o {{ {rows} }} }} [] path:source <urn:x1> ; path:end ?n }} }}"
        )
    });
}

const PGR: &str =
    "PREFIX tt: <http://w3id.org/tripletrail/fn#> PREFIX pgr: <http://w3id.org/tripletrail/pgr#>";

fn edges(rows: &str) -> String {
    format!("{{ SELECT (?s AS ?id) (?s AS ?source) (?o AS ?target) (1 AS ?cost) {{ {rows} }} }}")
}

fn route(input: &str) -> String {
    format!(
        "{PGR} SELECT * {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
           [] tt:function pgr:pgr_dijkstra ; pgr:start_vid <urn:x1> ; pgr:end_vid <urn:x2> ;
              pgr:seq ?seq . {input} }} }}"
    )
}

#[test]
fn routing_edges() {
    counts(|rows| route(&edges(rows)));
    // The branches of a UNION are read by threads of their own, and count together.
    counts(|rows| {
        let (one, two) = (edges(rows), edges(rows));
        route(&format!(
            "{{ SELECT ?id ?source ?target ?cost {{ {one} UNION {two} }} }}"
        ))
    });
}

/// The other sub-selects of a call, such as its points.
#[test]
fn routing_points() {
    counts(|rows| {
        route(&format!(
            "{{ SELECT (?s AS ?pid) (?o AS ?edge) (0.5 AS ?fraction) {{ {rows} }} }} {}",
            edges("?s <urn:n> 1 . ?o <urn:n> 2")
        ))
    });
}
