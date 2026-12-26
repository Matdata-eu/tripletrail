//! A write with a new term, and the reads after it, don't wait for a validation that takes long
//! (enterprise #298).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::NamedNode;
use tripletrail::oxigraph::sparql::{CancellationToken, QueryResults};

/// A chain, along which a path from each node takes minutes for all of them, and shapes with
/// such a path: as a constraint and as a rule.
fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    let data: String = (0..20_000)
        .map(|i| {
            format!(
                "<urn:e{i}> a <urn:Edge> ; <urn:next> <urn:e{}> ; <urn:from> <urn:n{i}> ; <urn:to> <urn:n{}> .\n",
                i + 1,
                i + 1
            )
        })
        .collect();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    for (graph, what) in [
        (
            "urn:shapes",
            "sh:property [ sh:path [ sh:zeroOrMorePath <urn:next> ] ; sh:minCount 2 ]",
        ),
        (
            "urn:rules",
            "sh:rule [ a sh:TripleRule ; sh:subject sh:this ; sh:predicate <urn:reaches> ;
               sh:object [ sh:path ( [ sh:zeroOrMorePath <urn:next> ] <urn:none> ) ] ]",
        ),
    ] {
        let shapes = format!(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .
             <urn:S> a sh:NodeShape ; sh:targetClass <urn:Edge> ; {what} ."
        );
        engine
            .load_into(
                NamedNode::new_unchecked(graph),
                RdfFormat::Turtle,
                shapes.as_bytes(),
            )
            .unwrap();
    }
    engine
}

fn rows(engine: &Engine, query: &str) -> Result<usize, String> {
    match engine.query(query).map_err(|e| e.to_string())? {
        QueryResults::Solutions(rows) => {
            let rows: Result<Vec<_>, _> = rows.collect();
            rows.map(|r| r.len()).map_err(|e| e.to_string())
        }
        _ => panic!("no solutions"),
    }
}

#[test]
fn writes_and_reads_go_on_beside_a_long_validation() {
    let engine = engine();
    let shapes = "SELECT ?c { SERVICE <http://w3id.org/tripletrail/pgr> {
        [] pgr:function pgr:pgr_dijkstra ; pgr:start_vid <urn:n0> ; pgr:end_vid <urn:n9> ;
           tt:shapes <urn:shapes> ; pgr:agg_cost ?c .
        { SELECT ?id ?source ?target (1 AS ?cost) {
            ?id <urn:from> ?source ; <urn:to> ?target } } } }";
    let rules = "SELECT ?s { SERVICE <http://w3id.org/tripletrail/pgr> {
        [] pgr:function tt:shaclRules ; tt:shapes <urn:rules> ; tt:subject ?s } }";
    for (i, query) in [shapes, rules].into_iter().enumerate() {
        let query = format!(
            "PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
             PREFIX tt: <http://w3id.org/tripletrail/fn#> {query}"
        );
        let token = CancellationToken::new();
        let stopped = engine.with_cancellation_token(token.clone());
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let long = scope.spawn(|| {
                let answer = rows(&stopped, &query);
                done.store(true, Ordering::SeqCst);
                answer
            });
            std::thread::sleep(Duration::from_millis(1500));
            let mut slowest = Duration::ZERO;
            for n in 0..5 {
                let started = Instant::now();
                engine
                    .load(
                        RdfFormat::Turtle,
                        format!("<urn:new{i}-{n}> <urn:val> \"new {i} {n}\" .").as_bytes(),
                    )
                    .unwrap();
                let read = format!("SELECT ?s {{ ?s <urn:val> \"new {i} {n}\" }}");
                assert_eq!(rows(&engine, &read), Ok(1));
                slowest = slowest.max(started.elapsed());
            }
            let running = !done.load(Ordering::SeqCst);
            let started = Instant::now();
            token.cancel();
            let answer = long.join().unwrap();
            assert!(running, "the validation was over too soon: {answer:?}");
            assert!(answer.is_err(), "{answer:?}");
            assert!(slowest < Duration::from_secs(1), "{slowest:?}: {query}");
            let stopping = started.elapsed();
            assert!(stopping < Duration::from_secs(2), "{stopping:?}: {query}");
        });
    }
}
