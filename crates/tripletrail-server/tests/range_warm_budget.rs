//! The range columns `serve` builds at start (#1327) stay within half the facet indexes'
//! budget, an eighth of the dataset's `maxMemory` or of `--memory-limit` (#1331): the columns
//! past it are left to the first query that needs them, and the log line says so.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Offers with a price and a valid-to date, 1,000 distinct values each.
fn engine() -> Engine {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n",
    );
    for i in 0..1000 {
        ttl.push_str(&format!(
            "ex:o{i} ex:price {i}.5 ; ex:validTo \"2026-01-01T00:00:00Z\"^^xsd:dateTime , \
             \"{}-01-01T00:00:00Z\"^^xsd:dateTime .\n",
            1000 + i
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    engine
}

fn handle(limits: Option<&std::path::Path>) -> tripletrail_server::Handle {
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine())],
        Options {
            threads: 1,
            limits: limits.map(std::path::Path::to_path_buf),
            ..Options::default()
        },
    )
    .unwrap();
    let handle = server.handle();
    server.spawn();
    handle
}

#[test]
fn the_range_warm_up_stays_within_its_share_of_the_memory_limit() {
    // Without a quota: both columns.
    let done = handle(None).warm_ranges("kg").unwrap();
    assert!(done.starts_with("range indexes: 2 built in"), "{done}");
    assert!(!done.contains("left"), "{done}");

    // A quota whose eighth holds neither column (each takes tens of kB).
    let dir = tripletrail_testdir::tempdir("range-warm-budget");
    let limits = dir.join("limits.json");
    std::fs::write(&limits, r#"{"datasets": {"kg": {"maxMemory": 80000}}}"#).unwrap();
    let done = handle(Some(&limits)).warm_ranges("kg").unwrap();
    assert!(done.starts_with("range indexes: 0 built in"), "{done}");
    assert!(
        done.ends_with(", 2 left to the first query that needs them (past 10 kB of memory)"),
        "{done}"
    );
}
