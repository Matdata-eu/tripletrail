//! A cross product stops soon after the query is cancelled (a timeout, #467): the evaluator's
//! cross join makes its rows one at a time and checks the token while making them, as no quad
//! is read then, and the id joins check it every few rows too.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::{CancellationToken, QueryResults};
use std::time::{Duration, Instant};
use tripletrail::Engine;

fn engine(n: usize) -> Engine {
    let d: String = (0..n)
        .map(|i| format!("<urn:s{i}> <urn:p> {i} .\n"))
        .collect();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, d.as_bytes()).unwrap();
    engine
}

/// Runs `query` on `engine`, cancelled after 200 ms, and returns how long it took and whether
/// it ended with an error.
fn cancelled_after_200ms(engine: &Engine, query: &str) -> (Duration, bool) {
    cancelled_after(engine, query, 200)
}

fn cancelled_after(engine: &Engine, query: &str, ms: u64) -> (Duration, bool) {
    let token = CancellationToken::new();
    let engine = engine.with_cancellation_token(token.clone());
    let start = Instant::now();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        token.cancel();
    });
    let failed = match engine.query(query) {
        Err(_) => true,
        Ok(QueryResults::Solutions(mut s)) => s.any(|r| r.is_err()),
        Ok(_) => false,
    };
    canceller.join().unwrap();
    (start.elapsed(), failed)
}

#[test]
fn cross_joins_stop_when_cancelled() {
    let engine = engine(300);
    for query in [
        // The evaluator (BIND keeps it out of the id joins): 8.1e9 rows.
        "SELECT (COUNT(*) AS ?n) { ?a ?b ?c . ?d ?e ?f . ?g ?h ?i . ?j ?k ?l BIND(1 AS ?x) }",
        // The id joins first, then the evaluator.
        "SELECT (COUNT(*) AS ?n) { ?a ?b ?c . ?d ?e ?f . ?g ?h ?i . ?j ?k ?l FILTER(?c + ?l > 0) }",
    ] {
        let (took, failed) = cancelled_after_200ms(&engine, query);
        assert!(failed, "{query}");
        eprintln!("{took:?} {query}");
        assert!(took < Duration::from_secs(2), "{query}: {took:?}");
    }
}

#[test]
fn what_follows_a_cross_join_stops_too() {
    // 6.25 million pairs, few enough for the id joins to make them all: the filter, the
    // computed column, the distinct rows and the groups after that look at the token (#1959).
    let engine = engine(2500);
    for query in [
        "SELECT (COUNT(*) AS ?n) { ?a ?b ?c . ?d ?e ?f FILTER(STR(?a) < STR(?d)) }",
        "SELECT (COUNT(?x) AS ?n) { ?a ?b ?c . ?d ?e ?f BIND(CONCAT(STR(?a), STR(?d)) AS ?x) }",
        "SELECT (COUNT(*) AS ?n) { SELECT DISTINCT ?a ?d { ?a ?b ?c . ?d ?e ?f } }",
        "SELECT (MAX(?k) AS ?n) { SELECT ?a ?f (SUM(?c + ?f) AS ?k) { ?a ?b ?c . ?d ?e ?f } GROUP BY ?a ?f }",
    ] {
        // Twice, as the token may be cancelled in the join or after it.
        for after in [300, 1200] {
            let (took, failed) = cancelled_after(&engine, query, after);
            eprintln!("{after} ms: {took:?} {failed} {query}");
            assert!(
                !failed || took < Duration::from_millis(after + 1500),
                "{after} ms: {took:?} {query}"
            );
        }
    }
}

#[test]
fn a_cancelled_hash_join_ends() {
    // Subqueries joined on ?k with 7 values over 1,000 subjects: hash joins of about 1.4e11
    // rows. Once cancelled, the join gives its error once and ends: a consumer that collects
    // errors and keeps pulling (the COUNT) must not get another error forever (#472 review).
    let d: String = (0..1000)
        .map(|i| format!("<urn:s{i}> <urn:r> <urn:k{}> .\n", i % 7))
        .collect();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, d.as_bytes()).unwrap();
    let query = "SELECT (COUNT(*) AS ?n) { { SELECT ?k ?a { ?a <urn:r> ?k } } { SELECT ?k ?b { ?b <urn:r> ?k } } { SELECT ?k ?c { ?c <urn:r> ?k } } { SELECT ?k ?d { ?d <urn:r> ?k } } FILTER(STR(?a) != STR(?d)) }";
    let (took, failed) = cancelled_after_200ms(&engine, query);
    eprintln!("{took:?} {query}");
    assert!(failed);
    assert!(took < Duration::from_secs(5), "{took:?}");
}

#[test]
fn cross_join_counts_need_no_rows() {
    // 300^3 rows, counted from the number of rows each side has.
    let engine = engine(300);
    let QueryResults::Solutions(mut s) = engine
        .query("SELECT (COUNT(*) AS ?n) { ?a ?b ?c . ?d ?e ?f . ?g ?h ?i }")
        .unwrap()
    else {
        panic!()
    };
    let n = s.next().unwrap().unwrap();
    assert_eq!(
        n.get("n").unwrap().to_string(),
        "\"27000000\"^^<http://www.w3.org/2001/XMLSchema#integer>"
    );
}

#[test]
fn a_long_geo_function_stops_when_cancelled() {
    // The functions are registered once per engine and shared by its queries (#186): a
    // long function still stops with the query that calls it, read from the call, not from
    // a token it was registered with.
    let engine = engine(1);
    // A sliver whose bounding box it hardly fills: a million points take about 10^9 tries.
    let query = "PREFIX st: <http://w3id.org/tripletrail/st#> \
         SELECT ?m { BIND(st:ST_GeneratePoints(\"POLYGON((0 0, 1000 1000, 1000 1000.000001, 0 0))\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>, 1000000) AS ?m) }";
    // A query of the same engine that is not cancelled first: the shared functions keep
    // no token of their own.
    let quick = "PREFIX st: <http://w3id.org/tripletrail/st#> \
         SELECT ?m { BIND(st:ST_GeometricMedian(\"MULTIPOINT(0 0, 2 0)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>) AS ?m) }";
    let Ok(QueryResults::Solutions(s)) = engine.query(quick) else {
        panic!("a solution")
    };
    let rows = s.collect::<Result<Vec<_>, _>>().unwrap();
    assert!(rows[0].get("m").is_some(), "{rows:?}");

    let (took, _) = cancelled_after_200ms(&engine, query);
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[test]
fn long_calls_and_the_rows_they_drop_stop_too() {
    let engine = engine(3000);
    let text = |step: usize| -> String {
        (0..60_000)
            .map(|i| char::from(b'a' + (i * step % 23 % 7) as u8))
            .collect()
    };
    let (a, b) = (text(5), text(11));
    let parts = |from: usize| -> String {
        let all: Vec<String> = (from..from + 5000).map(|i| i.to_string()).collect();
        all.join(";")
    };
    let (p, q) = (parts(0), parts(2500));
    let tt = "PREFIX tt: <http://w3id.org/tripletrail/fn#>
        PREFIX apf: <http://jena.apache.org/ARQ/property#>
        PREFIX geo: <http://www.opengis.net/ont/geosparql#>
        PREFIX geof: <http://www.opengis.net/def/function/geosparql/>";
    for query in [
        format!(r#"SELECT (tt:levenshtein("{a}", "{b}") AS ?x) {{}}"#),
        format!(r#"SELECT (tt:jaroWinkler("{a}", "{}") AS ?x) {{}}"#, "z".repeat(60_000)),
        format!(r#"SELECT (tt:ngramSimilarity("{a}", "{b}", 30000) AS ?x) {{}}"#),
        format!(
            r#"SELECT (COUNT(*) AS ?n) {{ ?a apf:strSplit ("{p}" ";") . ?a apf:strSplit ("{q}" ";") }}"#
        ),
        // One group, whose union is made at the end.
        r#"SELECT (geof:aggUnion(?g) AS ?u) { ?s ?p ?i
            BIND(STRDT(CONCAT("POLYGON((", STR(?i), " 0,", STR(?i + 2900), " 1,", STR(?i + 7), " 3000,",
                STR(?i), " 0))"), geo:wktLiteral) AS ?g) }"#
            .to_owned(),
    ] {
        let (took, failed) = cancelled_after_200ms(&engine, &format!("{tt} {query}"));
        let start = &query[..60];
        eprintln!("{took:?} {failed} {start}");
        assert!(failed, "{start}");
        assert!(took < Duration::from_secs(4), "{start}: {took:?}");
    }
}

#[test]
fn split_texts_join_on_their_parts() {
    let engine = engine(1);
    let query = r#"PREFIX apf: <http://jena.apache.org/ARQ/property#>
        SELECT ?a { ?a apf:strSplit ("é;b;;c;é;" ";") . ?a apf:strSplit ("x;c;é;y;" ";") }"#;
    let QueryResults::Solutions(rows) = engine.query(query).unwrap() else {
        panic!()
    };
    let mut found: Vec<String> = rows.map(|r| r.unwrap()["a"].to_string()).collect();
    found.sort();
    assert_eq!(found, ["\"c\"", "\"é\"", "\"é\""]);
}
