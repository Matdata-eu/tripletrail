//! The map's facet indexes stay within a quarter of the dataset's `maxMemory` or of
//! `--memory-limit` (#809, #796): a collection whose index needs more is counted and drawn
//! with queries instead, and the log says why. Without either limit they are made as before.

use std::time::Duration;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Two collections: a few stations, and lines long enough that their index is most of the
/// map's memory.
fn engine() -> Engine {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..5 {
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; ex:kind \"k{}\" ; \
             geo:hasGeometry [ geo:asWKT \"POINT({i} 50)\"^^geo:wktLiteral ] .\n",
            i % 2
        ));
    }
    for i in 0..200 {
        let points: Vec<String> = (0..200)
            .map(|j| {
                format!(
                    "{} {}",
                    4.0 + f64::from(j) * 0.001,
                    50.0 + f64::from(i) * 0.001
                )
            })
            .collect();
        ttl.push_str(&format!(
            "ex:l{i} a ex:Line ; ex:speed {} ; \
             geo:hasGeometry [ geo:asWKT \"LINESTRING({})\"^^geo:wktLiteral ] .\n",
            100 + i % 3,
            points.join(", ")
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    engine
}

struct Running {
    base: String,
    handle: tripletrail_server::Handle,
}

fn serve(limits: Option<&std::path::Path>) -> Running {
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine())],
        Options {
            threads: 2,
            limits: limits.map(std::path::Path::to_path_buf),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    Running { base, handle }
}

fn get(base: &str, path: &str) -> serde_json::Value {
    serde_json::from_str(
        &ureq::get(&format!("{base}{path}"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap()
}

fn map_bytes(base: &str) -> u64 {
    get(base, "/$/stats/kg")["datasets"]["/kg"]["memory"]["mapCaches"]
        .as_u64()
        .unwrap()
}

#[test]
fn a_facet_index_past_its_budget_is_not_made() {
    // Without a limit: both indexes, as before.
    let free = serve(None);
    let done = free.handle.warm_map("kg").unwrap();
    assert!(!done.contains("failed"), "{done}");
    let whole = map_bytes(&free.base);
    let lines = get(&free.base, "/kg/tiles/facets/Line");
    assert_eq!(lines["features"], 200, "{lines}");

    // A quota whose quarter holds the stations' index but not the lines'.
    let dir = tripletrail_testdir::tempdir("facet-index-budget");
    let limits = dir.join("limits.json");
    std::fs::write(
        &limits,
        format!(r#"{{"datasets": {{"kg": {{"maxMemory": {whole}}}}}}}"#),
    )
    .unwrap();
    let held = serve(Some(&limits));
    let done = held.handle.warm_map("kg").unwrap();
    assert!(
        done.contains("Line values: The facet index of Line needs more than"),
        "{done}"
    );
    assert!(!done.contains("Station values"), "{done}");
    // Not left for the background either: it would not fit there.
    assert!(!done.contains("made in the background"), "{done}");
    let bytes = map_bytes(&held.base);
    assert!(bytes <= whole / 4, "{bytes} of {whole}");
    // The same counts, read with queries, and a request does not make the index again.
    let counted = get(&held.base, "/kg/tiles/facets/Line");
    assert_eq!(counted["features"], 200, "{counted}");
    assert_eq!(counted["facets"], lines["facets"], "{counted}");
    assert!(map_bytes(&held.base) <= whole / 4);

    // A larger quota: the lines' index is made again.
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(
        &limits,
        format!(
            r#"{{"datasets": {{"kg": {{"maxMemory": {}}}}}}}"#,
            whole * 40
        ),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    let done = held.handle.warm_map("kg").unwrap();
    assert!(!done.contains("failed"), "{done}");
    assert!(map_bytes(&held.base) > whole / 4);

    // The server's --memory-limit bounds them the same way, without a quota.
    tripletrail::store::Store::set_memory_limit(usize::try_from(whole).unwrap());
    let limited = serve(None);
    let done = limited.handle.warm_map("kg").unwrap();
    assert!(
        done.contains("Line values: The facet index of Line needs more than"),
        "{done}"
    );
    assert!(map_bytes(&limited.base) <= whole / 4);
}
