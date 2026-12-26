//! A slow sub-select inside the `pgr:`, `path:`, `win:` and `st:` SERVICEs stops with the
//! query's cancellation token (a timeout) and keeps to its memory limit, as the same
//! sub-select does on its own.

use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::{CancellationToken, QueryResults};

/// Four copies of 300 rows joined, then a FILTER no row passes: billions of rows, none out.
const SLOW: &str = "?s <urn:n> ?a . ?b <urn:n> ?c . ?d <urn:n> ?e . ?o <urn:n> ?f \
                    FILTER(?a + ?c + ?e + ?f = -1)";

fn engine() -> Engine {
    let e = Engine::new_tripletrail();
    let nt: String = (0..300)
        .map(|i| {
            format!("<urn:x{i}> <urn:n> \"{i}\"^^<http://www.w3.org/2001/XMLSchema#integer> .\n")
        })
        .collect();
    e.load(RdfFormat::NTriples, nt.as_bytes()).unwrap();
    e
}

/// Runs `q` with a token cancelled after 300 ms; it must fail within a few seconds.
fn stops(q: &str) {
    let token = CancellationToken::new();
    let e = engine().with_cancellation_token(token.clone());
    let cancel = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        token.cancel();
    });
    let started = Instant::now();
    let result = match e.query(q) {
        Err(err) => Err(err.to_string()),
        Ok(QueryResults::Solutions(mut s)) => s
            .find_map(Result::err)
            .map_or(Ok(()), |e| Err(e.to_string())),
        Ok(_) => Ok(()),
    };
    cancel.join().unwrap();
    let error = result.expect_err(q);
    assert!(error.contains("cancelled"), "{q}: {error}");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{q}: took {:?}",
        started.elapsed()
    );
}

#[test]
fn path_edge_sub_select() {
    stops(&format!(
        "PREFIX path: <http://w3id.org/tripletrail/path#> SELECT * {{ SERVICE <http://w3id.org/tripletrail/path> {{
           {{ SELECT ?s ?o {{ {SLOW} }} }} [] path:source <urn:x1> ; path:end ?n }} }}"
    ));
}

#[test]
fn window_input() {
    stops(&format!(
        "PREFIX win: <http://w3id.org/tripletrail/window#> SELECT * {{ SERVICE <http://w3id.org/tripletrail/window> {{
           {{ SELECT ?s ?a {{ {SLOW} }} }} [] win:rowNumber ?r }} }}"
    ));
}

#[test]
fn st_input() {
    stops(&format!(
        "PREFIX st: <http://w3id.org/tripletrail/st#> SELECT * {{ SERVICE <http://w3id.org/tripletrail/st> {{
           [] st:function st:ST_Dump ; st:geom ?part .
           {{ SELECT ?s (STR(?a) AS ?geom) {{ {SLOW} }} }} }} }}"
    ));
}

const PGR: &str =
    "PREFIX tt: <http://w3id.org/tripletrail/fn#> PREFIX pgr: <http://w3id.org/tripletrail/pgr#>";

/// Edges from the subjects of `rows`, as an edge sub-select.
fn edges(rows: &str) -> String {
    format!("{{ SELECT (?s AS ?id) (?s AS ?source) (?o AS ?target) (1 AS ?cost) {{ {rows} }} }}")
}

/// Edges that take no time.
const FEW: &str = "?s <urn:n> 1 . ?o <urn:n> 2";

fn route(more: &str, edges: &str) -> String {
    format!(
        "{PGR} SELECT * {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
           [] tt:function pgr:pgr_dijkstra ; pgr:start_vid <urn:x1> ; pgr:end_vid <urn:x2> ;
              pgr:seq ?seq . {more} {edges} }} }}"
    )
}

#[test]
fn pgr_edge_sub_select() {
    stops(&route("", &edges(SLOW)));
}

/// The branches of a UNION are read by threads of their own.
#[test]
fn pgr_edge_sub_select_in_branches() {
    stops(&route(
        "",
        &format!(
            "{{ SELECT ?id ?source ?target ?cost {{ {} UNION {} }} }}",
            edges(FEW),
            edges(SLOW)
        ),
    ));
}

/// The other sub-selects of a call: points, turn restrictions and values for its parameters.
#[test]
fn pgr_other_sub_selects() {
    let few = edges(FEW);
    let points = "SELECT (?s AS ?pid) (?s AS ?edge) (0.5 AS ?fraction)";
    let turns = "SELECT (STR(?s) AS ?path) (1 AS ?cost)";
    stops(
        &route(&format!("{{ {points} {{ {SLOW} }} }}"), &few)
            .replace("pgr_dijkstra", "pgr_withPoints"),
    );
    stops(&route(&format!("{{ {turns} {{ {SLOW} }} }}"), &few).replace("pgr_dijkstra", "pgr_trsp"));
    stops(
        &route(&format!("{{ SELECT (?s AS ?end) {{ {SLOW} }} }}"), &few)
            .replace("pgr:end_vid <urn:x2>", "pgr:end_vid ?end"),
    );
}

/// The memory limit of the query holds for the rows a sub-select sorts.
#[test]
fn sub_selects_keep_to_the_memory_limit() {
    let rows = "{ SELECT ?s ?o ?a { ?s <urn:n> ?a . ?o <urn:n> ?b FILTER(?a < 20) } \
                ORDER BY (CONCAT(STR(?s), STR(?o))) }";
    let e = engine();
    for q in [
        route("", &edges(rows)),
        format!(
            "PREFIX path: <http://w3id.org/tripletrail/path#> SELECT * {{ SERVICE <http://w3id.org/tripletrail/path> {{
               {{ SELECT ?s ?o {{ {rows} }} }} [] path:source <urn:x1> ; path:end ?n }} }}"
        ),
        format!(
            "PREFIX win: <http://w3id.org/tripletrail/window#> SELECT * {{ SERVICE <http://w3id.org/tripletrail/window> {{
               {{ SELECT ?s ?a {{ {rows} }} }} [] win:rowNumber ?r }} }}"
        ),
        format!(
            "PREFIX st: <http://w3id.org/tripletrail/st#> SELECT * {{ SERVICE <http://w3id.org/tripletrail/st> {{
               [] st:function st:ST_Dump ; st:geom ?part .
               {{ SELECT ?s (\"POINT(1 1)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> AS ?geom) {{ {rows} }} }} }} }}"
        ),
    ] {
        let run = |e: &Engine| -> Result<usize, String> {
            let QueryResults::Solutions(s) = e.query(&q).map_err(|e| e.to_string())? else {
                panic!()
            };
            s.map(|r| r.map_err(|e| e.to_string()))
                .collect::<Result<Vec<_>, _>>()
                .map(|rows| rows.len())
        };
        let error = run(&e.with_query_memory(64 << 10)).expect_err(&q);
        assert!(error.contains("more memory than its limit"), "{q}: {error}");
        run(&e.with_query_memory(256 << 20)).expect(&q);
    }
}
