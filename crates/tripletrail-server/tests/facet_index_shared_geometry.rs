//! Features that share one large geometry (references located through the line they are on)
//! hold it once in the build of the map's facet index, not once each (#863): the build counts
//! the features plus the distinct geometries, so it fits a budget that the features times the
//! geometry's size would not, and the warm-up of an idle server does not run out of memory.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Points on the one long line.
const LINE_POINTS: usize = 20_000;
/// References that all have the line's geometry.
const REFERENCES: usize = 1_000;

fn engine() -> (Engine, usize) {
    let points: Vec<String> = (0..LINE_POINTS)
        .map(|j| {
            format!(
                "{:.6} {:.6}",
                4.0 + j as f64 * 0.0001,
                50.0 + j as f64 * 0.00005
            )
        })
        .collect();
    let wkt = format!("LINESTRING({})", points.join(", "));
    let mut ttl = format!(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:lineGeometry geo:asWKT \"{wkt}\"^^geo:wktLiteral .\n"
    );
    for i in 0..REFERENCES {
        ttl.push_str(&format!(
            "ex:r{i} a ex:Reference ; ex:kind \"k{}\" ; geo:hasGeometry ex:lineGeometry .\n",
            i % 3
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    (engine, wkt.len())
}

#[test]
fn features_sharing_one_geometry_hold_it_once() {
    let (engine, wkt) = engine();
    // A quota whose quarter holds the references and the line a few times over, but not one
    // copy of the line's WKT per reference.
    let quota = 4 * 8 * wkt;
    assert!(
        quota / 4 < REFERENCES * wkt / 10,
        "the test needs a larger line"
    );
    let dir = tripletrail_testdir::tempdir("facet-index-shared-geometry");
    let limits = dir.join("limits.json");
    std::fs::write(
        &limits,
        format!(r#"{{"datasets": {{"kg": {{"maxMemory": {quota}}}}}}}"#),
    )
    .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            limits: Some(limits),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    let done = handle.warm_map("kg").unwrap();
    assert!(!done.contains("needs more than"), "{done}");
    assert!(!done.contains("failed"), "{done}");
    let facets: serde_json::Value = serde_json::from_str(
        &ureq::get(&format!("{base}/kg/tiles/facets/Reference"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(facets["features"], REFERENCES, "{facets}");
    // The index kept counts the line once too, so that it leaves room for the others.
    let stats: serde_json::Value = serde_json::from_str(
        &ureq::get(&format!("{base}/$/stats/kg"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    let held = stats["datasets"]["/kg"]["memory"]["mapCaches"]
        .as_u64()
        .unwrap();
    assert!(held < (quota / 4) as u64, "{held} of {}", quota / 4);
}
