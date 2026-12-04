//! A function TripleTrail does not know, outside `tt:` and `st:`, is an error for each row, as
//! in Jena and Fuseki (#897): the query answers 200 with the value unbound, and a `FILTER` on it
//! keeps no row. It used to fail with a 500, which reads as a server fault.

use std::time::Duration;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

fn start() -> String {
    let engine = Engine::new().unwrap();
    engine
        .load(
            RdfFormat::Turtle,
            "<http://example.com/a> <http://example.com/p> 1 .\n\
             <http://example.com/b> <http://example.com/p> 2 .\n"
                .as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_string(), engine)],
        Options {
            timeout: Some(Duration::from_secs(30)),
            threads: 2,
            cors: false,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// The status and the rows of `query`.
fn ask(base: &str, query: &str) -> (u16, Vec<serde_json::Value>) {
    let r = match ureq::post(&format!("{base}/ds/query"))
        .set("Accept", "application/sparql-results+json")
        .send_form(&[("query", query)])
    {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            return (code, vec![r.into_string().unwrap().into()]);
        }
        Err(e) => panic!("{e}"),
    };
    let status = r.status();
    let body: serde_json::Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    (
        status,
        body["results"]["bindings"].as_array().unwrap().clone(),
    )
}

const GEOF: &str = "PREFIX geof: <http://www.opengis.net/def/function/geosparql/> \
                    PREFIX geo: <http://www.opengis.net/ont/geosparql#> ";

#[test]
fn an_unknown_function_in_a_bind_leaves_its_value_unbound() {
    let base = start();
    let (status, rows) = ask(
        &base,
        &format!(
            "{GEOF}SELECT ?x {{ BIND(geof:sfIntersect(\"POINT(0 0)\", \"POINT(0 0)\") AS ?x) }}"
        ),
    );
    assert_eq!(status, 200, "{rows:?}");
    assert_eq!(rows, [serde_json::json!({})]);
    // The function it was meant to be still answers.
    let (status, rows) = ask(
        &base,
        &format!(
            "{GEOF}SELECT ?x {{ BIND(geof:sfIntersects(\"POINT(0 0)\"^^geo:wktLiteral, \
             \"POINT(0 0)\"^^geo:wktLiteral) AS ?x) }}"
        ),
    );
    assert_eq!(status, 200, "{rows:?}");
    assert_eq!(rows[0]["x"]["value"], "true", "{rows:?}");
}

#[test]
fn an_unknown_function_in_a_filter_keeps_no_row() {
    let base = start();
    let (status, rows) = ask(
        &base,
        &format!(
            "{GEOF}SELECT ?s {{ ?s ?p ?o FILTER(geof:sfIntersect(\"POINT(0 0)\", \"POINT(0 0)\")) }}"
        ),
    );
    assert_eq!(status, 200, "{rows:?}");
    assert!(rows.is_empty(), "{rows:?}");
    // Under a `!`, as in Jena: the error stays an error, so no row either.
    let (status, rows) = ask(
        &base,
        "SELECT ?s { ?s ?p ?o FILTER(!<http://example.com/fn#nope>(?o)) }",
    );
    assert_eq!(status, 200, "{rows:?}");
    assert!(rows.is_empty(), "{rows:?}");
}

#[test]
fn a_misspelt_full_iri_leaves_its_value_unbound_on_every_row() {
    let base = start();
    let (status, rows) = ask(
        &base,
        "SELECT ?s ?x { ?s <http://example.com/p> ?o \
         BIND(<http://www.w3.org/2005/xpath-functions#upper-cas>(STR(?o)) AS ?x) } ORDER BY ?s",
    );
    assert_eq!(status, 200, "{rows:?}");
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().all(|r| r.get("x").is_none()), "{rows:?}");
    // TripleTrail's own namespaces keep #723's 400 with the nearest name.
    let (status, body) = ask(
        &base,
        "PREFIX tt: <http://w3id.org/tripletrail/fn#> SELECT ?x { BIND(tt:cosin(1, 2) AS ?x) }",
    );
    assert_eq!(status, 400);
    assert!(
        body[0]
            .as_str()
            .unwrap()
            .contains("did you mean tt:cosine?"),
        "{body:?}"
    );
}
