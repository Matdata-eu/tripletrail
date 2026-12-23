//! The map's facets of many collections with a search (`q`) under a small query memory
//! (#994): a collection whose share of the request's query memory is too small is counted
//! again alone with all of it, and one that still does not fit is marked, not counted, rather
//! than fail the facets of every collection. A test file of its own: the memory limits are the
//! process's too.

use serde_json::Value;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const CLASSES: usize = 8;
const EACH: usize = 3_000;

/// [`CLASSES`] classes of [`EACH`] points each, every one labelled "Brussel …", with a facet
/// of seven values.
fn data() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n",
    );
    for c in 0..CLASSES {
        for i in 0..EACH {
            let x = 4.3 + (i % 100) as f64 * 0.012;
            let y = 49.9 + (i / 100) as f64 * 0.02;
            ttl.push_str(&format!(
                "ex:c{c}f{i} a ex:Class{c} ; rdfs:label \"Brussel {c} {i}\" ; ex:kind \"k{}\" ; \
                 geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n",
                i % 7
            ));
        }
    }
    ttl
}

fn facets(url: &str) -> (u16, Value) {
    let (status, body) = match ureq::get(url).call() {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(s, r)) => (s, r.into_string().unwrap()),
        Err(e) => panic!("{url}: {e}"),
    };
    let json = serde_json::from_str(&body).unwrap_or(Value::String(body));
    (status, json)
}

#[test]
fn a_collection_too_large_for_its_share_is_counted_alone_or_marked() {
    let dir = tripletrail_testdir::tempdir("facets-memory");
    let limits = dir.join("limits.json");
    // `roomy` holds every collection's facets; `fits` holds one collection's with the whole
    // query memory, but not with the share each gets when they are counted at once; `tight`
    // holds none.
    std::fs::write(
        &limits,
        r#"{ "datasets": {
            "roomy": { "queryMemory": "512MiB" },
            "fits": { "queryMemory": "40MiB" },
            "tight": { "queryMemory": "20MiB" } } }"#,
    )
    .unwrap();
    let ttl = data();
    let engines = ["roomy", "fits", "tight"].map(|name| {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        (name.to_owned(), engine)
    });
    let server = Server::bind(
        "127.0.0.1:0",
        engines,
        Options {
            threads: 4,
            limits: Some(limits),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    for name in ["roomy", "fits", "tight"] {
        handle.warm_map(name).unwrap();
    }
    let all: String = (0..CLASSES)
        .map(|c| format!("collection=Class{c}&"))
        .collect();
    let url = |ds: &str| format!("{base}/{ds}/tiles/facets?{all}q=brussel");

    let (status, roomy) = facets(&url("roomy"));
    assert_eq!(status, 200, "{roomy}");
    assert_eq!(roomy["features"], CLASSES * EACH, "{roomy}");
    assert!(roomy.get("uncounted").is_none(), "{roomy}");

    // Each collection counted alone once its share failed: the same answer.
    let (status, fits) = facets(&url("fits"));
    assert_eq!(status, 200, "{fits}");
    assert!(fits.get("uncounted").is_none(), "{fits}");
    assert_eq!(fits["features"], roomy["features"]);
    assert_eq!(fits["collections"], roomy["collections"]);
    assert_eq!(fits["shared"], roomy["shared"]);

    // Too large even alone: every collection marked, none failing the request.
    let (status, tight) = facets(&url("tight"));
    assert_eq!(status, 200, "{tight}");
    let names: Vec<String> = (0..CLASSES).map(|c| format!("Class{c}")).collect();
    assert_eq!(tight["uncounted"], serde_json::json!(names), "{tight}");
    assert_eq!(tight["features"], 0, "{tight}");
    for c in tight["collections"].as_array().unwrap() {
        assert_eq!(c["counted"], false, "{c}");
        assert!(c["features"].is_null(), "{c}");
        assert!(
            c["error"]
                .as_str()
                .is_some_and(|e| e.contains("more memory than its limit")),
            "{c}"
        );
    }
}

/// The feature list of a box with a filter tests both in the facet index, without a query over
/// the box's features (#1619): a query memory too small for that query does not matter to it.
/// Without the index the query runs, and fails.
#[test]
fn a_filtered_box_is_listed_from_the_facet_index() {
    let dir = tripletrail_testdir::tempdir("list-memory");
    let limits = dir.join("limits.json");
    std::fs::write(
        &limits,
        r#"{ "datasets": { "tight": { "queryMemory": "16KiB" }, "cold": { "queryMemory": "16KiB" } } }"#,
    )
    .unwrap();
    let ttl = data();
    let engines = ["roomy", "tight", "cold"].map(|name| {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        (name.to_owned(), engine)
    });
    let server = Server::bind(
        "127.0.0.1:0",
        engines,
        Options {
            threads: 4,
            limits: Some(limits),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    handle.warm_map("tight").unwrap();
    let list = |ds: &str| {
        facets(&format!(
            "{base}/{ds}/tiles/features?collection=Class0&kind=k3&bbox=4.2,49.8,5.05,60&limit=5"
        ))
    };
    let (status, tight) = list("tight");
    assert_eq!(status, 200, "{tight}");
    let (status, roomy) = list("roomy");
    assert_eq!(status, 200, "{roomy}");
    assert!(roomy["total"].as_u64().unwrap() > 200, "{roomy}");
    assert_eq!(tight, roomy);
    assert_eq!(list("cold").0, 503);
}
