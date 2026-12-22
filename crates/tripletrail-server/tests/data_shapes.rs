//! The SHACL shapes the data holds, read in place (#1482, DR 0019): node shapes in any graph
//! are a layer of their own, generated < pack < data < own set. A SPARQL update that changes
//! one changes what the readers read at once, and the own set (the Shapes page) still wins.

use std::path::Path;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Stations and operators, and a shape for stations in a graph of its own.
const DATA: &str = r##"@prefix ex: <http://example.com/> .
    @prefix sh: <http://www.w3.org/ns/shacl#> .
    @prefix tts: <http://w3id.org/tripletrail/shapes#> .
    ex:s1 a ex:Station ; ex:name "One" ; ex:operator ex:o1 .
    ex:s2 a ex:Station ; ex:name "Two" .
    ex:o1 a ex:Operator ; ex:name "Op" .
    GRAPH <urn:model> {
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:color "#123456" ;
            sh:property [ sh:path ex:name ; sh:name "Station name" ] .
    }"##;

fn start(dir: &Path) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// The map's shapes as N-Triples, and the `TripleTrail-Shapes` header.
fn shapes(base: &str) -> (String, String) {
    let r = ureq::get(&format!("{base}/$/datasets/kg/shapes?reader=map"))
        .set("Accept", "application/n-triples")
        .call()
        .unwrap();
    let source = r.header("TripleTrail-Shapes").unwrap_or("").to_owned();
    (r.into_string().unwrap(), source)
}

fn color(base: &str) -> Option<String> {
    let (nt, _) = shapes(base);
    let station = "<http://example.com/StationShape> <http://w3id.org/tripletrail/shapes#color> \"";
    nt.lines()
        .find_map(|l| l.strip_prefix(station))
        .map(|rest| rest.split('"').next().unwrap().to_owned())
}

fn update(base: &str, update: &str) {
    let r = ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(update);
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn the_shapes_in_the_data_are_read_in_place_and_follow_updates() {
    let dir = tripletrail_testdir::tempdir("data-shapes");
    let base = start(&dir);
    // Read from its graph with no copy step, and named in the header.
    assert_eq!(color(&base).as_deref(), Some("#123456"));
    let (nt, source) = shapes(&base);
    assert!(source.contains("dataShapes=1"), "{source}");
    assert!(nt.contains("\"Station name\""), "{nt}");

    // An update that changes the shape changes what the readers read, at once.
    update(
        &base,
        r##"PREFIX tts: <http://w3id.org/tripletrail/shapes#>
           DELETE { GRAPH <urn:model> { <http://example.com/StationShape> tts:color ?c } }
           INSERT { GRAPH <urn:model> { <http://example.com/StationShape> tts:color "#654321" } }
           WHERE { GRAPH <urn:model> { <http://example.com/StationShape> tts:color ?c } }"##,
    );
    assert_eq!(color(&base).as_deref(), Some("#654321"));

    // The own set (what the Shapes page writes) wins over the data's shapes.
    let own = r##"@prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .
        <http://example.com/StationShape> a sh:NodeShape ;
            sh:targetClass <http://example.com/Station> ; tts:color "#000000" ."##;
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/own.ttl"))
        .set("Content-Type", "text/turtle")
        .send_string(own);
    assert!(r.is_ok(), "{r:?}");
    assert_eq!(color(&base).as_deref(), Some("#000000"));
    let r = ureq::delete(&format!("{base}/$/datasets/kg/shapes/files/own.ttl")).call();
    assert!(r.is_ok(), "{r:?}");
    assert_eq!(color(&base).as_deref(), Some("#654321"));

    // Removed from the data, the station's shape is a generated one again.
    update(&base, "DROP GRAPH <urn:model>");
    assert_eq!(color(&base), None);
    assert!(!shapes(&base).1.contains("dataShapes"));
}

#[test]
fn a_dataset_can_run_on_the_shapes_in_its_data_alone() {
    let dir = tripletrail_testdir::tempdir("data-shapes-only");
    let base = start(&dir);
    let classes = |base: &str| -> Vec<String> {
        let v: serde_json::Value = ureq::get(&format!("{base}/kg/search/classes"))
            .call()
            .unwrap()
            .into_string()
            .map(|t| serde_json::from_str(&t).unwrap())
            .unwrap();
        v["classes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["class"].as_str().unwrap_or("").to_owned())
            .collect()
    };
    let all = classes(&base);
    assert!(
        all.contains(&"http://example.com/Operator".to_owned()),
        "{all:?}"
    );
    // Only the classes with shapes (#1481): the data's shape is one.
    let r = ureq::post(&format!("{base}/$/datasets/kg/generated-shapes"))
        .query("generatedShapes", "false")
        .call();
    assert!(r.is_ok(), "{r:?}");
    let only = classes(&base);
    assert_eq!(only, vec!["http://example.com/Station".to_owned()]);
}
