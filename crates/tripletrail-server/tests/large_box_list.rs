//! The map's feature list of a box with more than 50,000 features and a filter whose values the
//! facet index does not hold, such as a text facet (#1624): the box's features are named in
//! chunks, so that no query holds the whole box, and an area or a search is tested in memory.
//! A test file of its own: the memory limits are the process's too.

use serde_json::Value;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const POINTS: usize = 52_000;

/// [`POINTS`] stops on a grid, each named after its number and its line, and one depot.
fn data() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         ex:depot a ex:Depot ; geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n",
    );
    for i in 0..POINTS {
        let (x, y) = (
            4.0 + (i % 260) as f64 * 0.004,
            50.0 + (i / 260) as f64 * 0.005,
        );
        ttl.push_str(&format!(
            "ex:s{i} a ex:Stop ; rdfs:label \"Stop {i} line{}\" ; ex:kind \"k{}\" ; \
             geo:hasGeometry [ geo:asWKT \"POINT({x:.3} {y:.3})\"^^geo:wktLiteral ] .\n",
            i % 11,
            i % 7
        ));
    }
    ttl
}

fn get(url: &str) -> (u16, Value) {
    let (status, body) = match ureq::get(url).call() {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(s, r)) => (s, r.into_string().unwrap()),
        Err(e) => panic!("{url}: {e}"),
    };
    let json = serde_json::from_str(&body).unwrap_or(Value::String(body));
    (status, json)
}

#[test]
fn a_large_box_is_listed_in_chunks_with_a_filter_the_index_does_not_hold() {
    let dir = tripletrail_testdir::tempdir("large-box-list");
    let limits = dir.join("limits.json");
    std::fs::write(
        &limits,
        r#"{ "datasets": { "tight": { "queryMemory": "4MiB" }, "tightcold": { "queryMemory": "4MiB" } } }"#,
    )
    .unwrap();
    let ttl = data();
    let engines = ["warm", "cold", "tight", "tightcold"].map(|name| {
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
    for name in ["warm", "tight"] {
        let done = handle.warm_map(name).unwrap();
        assert!(!done.contains("failed"), "{done}");
    }
    let list = |ds: &str, filters: &str| {
        get(&format!(
            "{base}/{ds}/tiles/features?collection=Stop&bbox=3.9,49.9,5.2,51.5&limit=500&{filters}"
        ))
    };
    let area = "area=POLYGON((4.1%2050.1,4.9%2050.1,4.5%2050.9,4.1%2050.1))";
    for (filters, some) in [
        ("label.text=line3", 4_700..4_800),
        ("label.text=line3&kind=k2", 600..700),
        (&format!("label.text=line3&{area}"), 1_000..2_000),
        (
            "label.text=line3&area=POINT(4.5%2050.5)&rel=dwithin&dist=5000",
            10..300,
        ),
        (
            "label.text=line3&area=layer:Depot&rel=dwithin&dist=5000",
            10..300,
        ),
        ("label.text=line3&q=51999", 0..1),
        (&format!("label.text=line3&q=stop&{area}"), 1_000..2_000),
        (area, 10_000..20_000),
    ] {
        let (status, warm) = list("warm", filters);
        assert_eq!(status, 200, "{filters}: {warm}");
        let (status, cold) = list("cold", filters);
        assert_eq!(status, 200, "{filters}: {cold}");
        assert_eq!(warm, cold, "{filters}");
        let total = warm["total"].as_u64().unwrap();
        assert!(some.contains(&total), "{filters}: {total}");
    }

    // Within a query memory that the query over the whole box does not fit in.
    let (status, tight) = list("tight", "label.text=line3");
    assert_eq!(status, 200, "{tight}");
    assert_eq!(tight, list("warm", "label.text=line3").1);
    assert_eq!(list("tightcold", "label.text=line3").0, 503);
}
