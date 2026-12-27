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

/// Answers that are made whole before their first byte count against the query memory too, and
/// say so with a 503 like any other query; the formats that go out row by row need little.
#[test]
fn answers_that_are_held_whole_count_against_the_query_memory() {
    let _one = PROCESS.lock().unwrap_or_else(|e| e.into_inner());
    tripletrail::set_query_memory(0);
    let data: String = (0..20_000)
        .map(|i| format!("<urn:s{i}> <urn:p> \"the text of thing {i}\" .\n"))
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
    let ask = |accept: &str, query: &str, memory: &str| {
        let answer = ureq::get(&format!("{base}/ds/query"))
            .set("Accept", accept)
            .query("query", query)
            .query("query-memory", memory)
            .call();
        match answer {
            Ok(r) => (r.status(), String::new()),
            Err(ureq::Error::Status(status, r)) => (status, r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    let rows = "SELECT ?s ?o { ?s <urn:p> ?o }";
    let triples = "CONSTRUCT { ?s <urn:q> ?o } { ?s <urn:p> ?o }";
    let mut whole = vec![("application/rdf+json", triples)];
    if cfg!(feature = "geoparquet") {
        whole.push(("application/vnd.apache.parquet", rows));
    }
    for (accept, query) in whole {
        let (status, message) = ask(accept, query, "1MB");
        assert_eq!(status, 503, "{accept}: {message}");
        assert!(message.contains("more memory than its limit"), "{message}");
        assert_eq!(ask(accept, query, "64MB").0, 200, "{accept}");
    }
    for (accept, query) in [
        ("application/sparql-results+json", rows),
        ("application/sparql-results+xml", rows),
        ("text/csv", rows),
        ("text/tab-separated-values", rows),
        ("text/turtle", triples),
        ("application/n-triples", triples),
        ("application/rdf+xml", triples),
        ("application/ld+json", triples),
        ("application/trix", triples),
    ] {
        assert_eq!(ask(accept, query, "1MB").0, 200, "{accept}");
    }
}

/// A validation whose results or whose rules hold too much is a 503 as well, not a 422 that
/// blames the shapes.
#[test]
fn a_validation_past_the_query_memory_is_a_503() {
    let _one = PROCESS.lock().unwrap_or_else(|e| e.into_inner());
    let data: String = (0..5_000)
        .map(|i| format!("<urn:s{i}> <urn:p> \"the text of thing {i}\" .\n"))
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
    let validate = |what: &str| {
        let shapes = format!(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             <urn:Shape> a sh:NodeShape ; sh:targetNode <urn:s1> ; {what} ."
        );
        match ureq::post(&format!("{base}/ds/shacl"))
            .set("Content-Type", "text/turtle")
            .send_string(&shapes)
        {
            Ok(r) => (r.status(), r.into_string().unwrap()),
            Err(ureq::Error::Status(status, r)) => (status, r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    let constraint = "sh:sparql [ sh:select \"SELECT $this ?value { ?s <urn:p> ?value }\" ]";
    let rule = "sh:rule [ a sh:SPARQLRule ; \
                sh:construct \"CONSTRUCT { ?s <urn:q> ?o } { ?s <urn:p> ?o }\" ]";
    for what in [constraint, rule] {
        tripletrail::set_query_memory(256 << 10);
        let (status, message) = validate(what);
        assert_eq!(status, 503, "{message}");
        assert!(message.contains("more memory than its limit"), "{message}");
        tripletrail::set_query_memory(0);
        assert_eq!(validate(what).0, 200);
    }
}

/// The report of a validation counts too, on every route that gives one: whole when it fits,
/// and else a 503 that says which limit.
#[test]
fn a_report_past_the_query_memory_is_a_503() {
    const THINGS: usize = 3_000;
    let _one = PROCESS.lock().unwrap_or_else(|e| e.into_inner());
    let things: String = (0..THINGS)
        .map(|i| format!("<urn:s{i}> a <urn:Thing> ; <urn:p> \"the text of thing {i}\" .\n"))
        .collect();
    let property = "sh:property [ sh:path <urn:p> ; sh:maxLength 3 ]";
    let shapes = format!(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         <urn:Shape> a sh:NodeShape ; sh:targetClass <urn:Thing> ; {property} , [ \
         sh:path <urn:p> ; sh:maxLength 4 ] ."
    );
    let engine = || {
        let engine = Engine::new_tripletrail();
        let graph = tripletrail::oxigraph::model::NamedNode::new_unchecked("urn:shapes");
        engine
            .load_into(graph, RdfFormat::Turtle, shapes.as_bytes())
            .unwrap();
        engine
    };
    let full = engine();
    full.load(RdfFormat::Turtle, things.as_bytes()).unwrap();
    let dir = tripletrail_testdir::tempdir("report-memory");
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_owned(), full), ("strict".to_owned(), engine())],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            admin_token: Some("token".to_owned()),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let ask = |method: &str, path: &str, accept: &str, body: &str| {
        let sent = ureq::request(method, &format!("{base}/{path}"))
            .set("Authorization", "Bearer token")
            .set("Content-Type", "text/turtle")
            .set("Accept", accept)
            .send_string(body);
        match sent {
            Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    let on_dataset = "$/datasets/ds/validate?shapes=urn:shapes&limit=100000";
    let (triples, json) = ("application/n-triples", "application/json");
    let routes = [
        ("ds/shacl", triples, shapes.as_str()),
        (on_dataset, triples, ""),
        (on_dataset, json, ""),
    ];
    for (path, accept, body) in routes {
        tripletrail::set_query_memory(1 << 20);
        let (status, message) = ask("POST", path, accept, body);
        assert_eq!(status, 503, "{message}");
        for part in ["more memory than its limit", "1048576", "--query-memory"] {
            assert!(message.contains(part), "{message}");
        }
        // Within the limit it is the report there is without one.
        let count = |limit: usize| {
            tripletrail::set_query_memory(limit);
            let (status, text) = ask("POST", path, accept, body);
            assert_eq!(status, 200, "{text}");
            if accept == triples {
                return text.matches("#result> ").count();
            }
            let answer: serde_json::Value = serde_json::from_str(&text).unwrap();
            // The keys keep their order.
            assert_eq!(answer.to_string(), text);
            assert_eq!(answer["resultCount"], 2 * THINGS);
            assert_eq!(answer["truncated"], false);
            assert_eq!(answer["conforms"], false);
            answer["results"].as_array().unwrap().len()
        };
        assert_eq!(count(64 << 20), 2 * THINGS);
        assert_eq!(count(0), 2 * THINGS);
    }
    // A list of a few of them needs little, and still counts them all.
    tripletrail::set_query_memory(1 << 20);
    let few = "$/datasets/ds/validate?shapes=urn:shapes&limit=10";
    let (status, text) = ask("POST", few, json, "");
    assert_eq!(status, 200, "{text}");
    let answer: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["resultCount"], 2 * THINGS);
    assert_eq!(answer["results"].as_array().unwrap().len(), 10);
    assert_eq!(answer["truncated"], true);

    // A write that is refused lists few of its violations and counts them all.
    let file = "$/datasets/strict/shapes/files/things.ttl";
    assert!(ask("PUT", file, "*/*", &shapes).0 < 300);
    let refuse = "$/datasets/strict/on-violation?onViolation=refuse";
    let (status, text) = ask("POST", refuse, "*/*", "");
    assert_eq!(status, 200, "{text}");
    tripletrail::set_query_memory(8 << 20);
    let (status, text) = ask("POST", "strict/data", json, &things);
    assert_eq!(status, 422, "{text}");
    let answer: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["resultCount"], 2 * THINGS);
    // One node with very many of them is past the limit; nothing is written.
    let values: Vec<String> = (0..20_000).map(|i| format!("\"value {i}\"")).collect();
    let one = format!("<urn:one> a <urn:Thing> ; <urn:p> {} .", values.join(", "));
    let (status, message) = ask("POST", "strict/data", json, &one);
    assert_eq!(status, 503, "{message}");
    assert!(message.contains("more memory than its limit"), "{message}");
    tripletrail::set_query_memory(0);
    let (_, text) = ask("GET", "strict/data?default", triples, "");
    assert_eq!(text, "");
}
