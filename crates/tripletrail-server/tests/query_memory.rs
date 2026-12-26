//! A query stopped by the memory limit (#189) is counted as a memory trip in `/$/metrics`,
//! not as a timeout. A test file of its own: the limit is for the whole process.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Subqueries joined on ?k (7 values over 140 subjects): 56,000 rows in hash joins.
const QUERY: &str = "SELECT (COUNT(*) AS ?n) { { SELECT ?k ?a { ?a <urn:r> ?k } } { SELECT ?k ?b { ?b <urn:r> ?k } } { SELECT ?k ?c { ?c <urn:r> ?k } } FILTER(STR(?a) != STR(?c)) }";

/// The tests here set the process's limit (or need it unset): one at a time.
static PROCESS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn memory_trips_are_counted_apart_from_timeouts() {
    let _one = PROCESS.lock().unwrap_or_else(|e| e.into_inner());
    let data: String = (0..140)
        .map(|i| format!("<urn:s{i}> <urn:r> <urn:k{}> .\n", i % 7))
        .collect();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    tripletrail::set_query_memory(64 << 10);
    match ureq::get(&format!("{base}/ds/query"))
        .query("query", QUERY)
        .call()
    {
        Err(ureq::Error::Status(503, r)) => {
            let message = r.into_string().unwrap();
            assert!(message.contains("more memory than its limit"), "{message}");
        }
        other => panic!("expected a 503, got {other:?}"),
    }
    let expected = [
        r#"tripletrail_requests_total{dataset="ds",operation="query",status="503"} 1"#,
        r#"tripletrail_budget_trips_total{dataset="ds",budget="memory"} 1"#,
        r#"tripletrail_budget_trips_total{dataset="ds",budget="rows"} 0"#,
        r#"tripletrail_timeouts_total{dataset="ds"} 0"#,
    ];
    let mut metrics = String::new();
    for _ in 0..500 {
        metrics = ureq::get(&format!("{base}/$/metrics"))
            .call()
            .unwrap()
            .into_string()
            .unwrap();
        if expected
            .iter()
            .all(|line| metrics.lines().any(|l| l == *line))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    for line in expected {
        assert!(metrics.lines().any(|l| l == line), "{line}\n{metrics}");
    }
}

/// A query with an `OFFSET` that a limit stops is a `503` each time, and its rows so far are not
/// kept for the next one (#2342).
#[test]
fn a_stopped_query_with_an_offset_is_no_empty_answer() {
    let _one = PROCESS.lock().unwrap_or_else(|e| e.into_inner());
    let data: String = (0..100)
        .map(|i| format!("<urn:s{i}> <urn:val> {i} .\n"))
        .collect();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let options = Options {
        threads: 2,
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", [("ds".to_owned(), engine)], options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let ask = |query: &str| {
        let sent = ureq::get(&format!("{base}/ds/query"))
            .query("query", query)
            .set("Accept", "text/csv")
            .call();
        match sent {
            Ok(r) => (r.status(), r.into_string().unwrap()),
            Err(ureq::Error::Status(status, r)) => (status, r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    let rows = "{ ?a <urn:val> ?x . ?b <urn:val> ?y }";
    let sorted =
        format!("SELECT ?x ?y {rows} ORDER BY (CONCAT(STR(?a), STR(?b))) LIMIT 5000 OFFSET 100");
    let grouped = format!(
        "SELECT (COUNT(*) AS ?n) {{ SELECT ?x ?y {rows} \
         ORDER BY (CONCAT(STR(?a), STR(?b))) LIMIT 5000 OFFSET 100 }}"
    );
    tripletrail::set_query_memory(64 << 10);
    for query in [&sorted, &grouped, &sorted, &grouped] {
        let (status, text) = ask(query);
        assert_eq!(status, 503, "{query}: {text}");
    }
    tripletrail::set_query_memory(0);
    assert_eq!(ask(&sorted).1.lines().count(), 5001);
    assert_eq!(ask(&grouped).1.lines().last(), Some("5000"));
}

/// A test against a constant box whose index candidates, as a `VALUES` block of their
/// literals, would pass the query memory is left to the `FILTER` (#1551): the block was
/// copied on its way to the evaluator and counted nowhere, so concurrent map queries over a
/// large box each held several times the limit. The candidates join as a table of their term
/// ids instead (#1556). The answer stays the same.
#[test]
fn a_box_test_past_the_query_memory_is_left_to_the_filter() {
    let _one = PROCESS.lock().unwrap_or_else(|e| e.into_inner());
    tripletrail::set_query_memory(0);
    // 4,000 polygons of 40 corners on a grid; the box holds a quarter of them.
    let mut data = String::new();
    for i in 0..4000 {
        let (x, y) = (f64::from(i % 80), f64::from(i / 80));
        let ring: Vec<String> = (0..40)
            .map(|k| {
                let a = f64::from(k) * std::f64::consts::TAU / 40.0;
                format!("{:.6} {:.6}", x + 0.3 * a.cos(), y + 0.3 * a.sin())
            })
            .collect();
        data.push_str(&format!(
            "<urn:f{i}> <http://www.opengis.net/ont/geosparql#hasGeometry> <urn:g{i}> .\n\
             <urn:g{i}> <http://www.opengis.net/ont/geosparql#asWKT> \"POLYGON(({}, {}))\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .\n",
            ring.join(", "),
            ring[0]
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::NTriples, data.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let query = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
        PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
        SELECT (COUNT(*) AS ?n) { ?f geo:hasGeometry ?g . ?g geo:asWKT ?w
          FILTER(geof:sfIntersects(?w, \"POLYGON((-1 -1, 39.5 -1, 39.5 24.5, -1 24.5, -1 -1))\"^^geo:wktLiteral)) }";
    let ask = |service: &str, memory: Option<&str>| {
        let mut r = ureq::get(&format!("{base}/ds/{service}")).query("query", query);
        if let Some(m) = memory {
            r = r.query("query-memory", m);
        }
        r.call().unwrap().into_string().unwrap()
    };
    let spatial = |memory| {
        let v: serde_json::Value = serde_json::from_str(&ask("explain", memory)).unwrap();
        v["spatial"].clone()
    };
    // Each candidate's literal is about 700 bytes: 1,000 of them, about 2.8 MB in all copies.
    let free = spatial(None);
    assert_eq!(free["values_over_memory"], 0, "{free}");
    assert_eq!(free["candidates"], 1000, "{free}");
    let bounded = spatial(Some("1MB"));
    assert_eq!(bounded["values_over_memory"], 1, "{bounded}");
    // Joined as a table of the candidates' term ids (#1556): the index still narrows the rows.
    assert_eq!(bounded["id_blocks"], 1, "{bounded}");
    assert_eq!(free["id_blocks"], 0, "{free}");
    let count = |memory| {
        let v: serde_json::Value = serde_json::from_str(&ask("query", memory)).unwrap();
        v["results"]["bindings"][0]["n"]["value"].clone()
    };
    assert_eq!(count(None), "1000");
    assert_eq!(count(Some("1MB")), "1000");
}
