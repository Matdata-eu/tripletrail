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

/// A dry change of a track to 900 km/h: its violations.
fn violations(base: &str) -> Vec<serde_json::Value> {
    let track = "https%3A%2F%2Fexample.org%2Frail%23T1";
    let r = ureq::request("PATCH", &format!("{base}/kg/api/v1/Track/{track}?dry=true"))
        .set("Content-Type", "application/merge-patch+json")
        .send_string(r#"{"maxSpeed":900}"#)
        .unwrap();
    let answer: serde_json::Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    answer["violations"].as_array().unwrap().clone()
}

/// A SPARQL constraint in the data takes its prefixes from an ontology (#1723): the record is
/// checked, and the effective set compiles on its own. When the prefix is missing, the answer
/// says that nothing was checked, and is not an empty list.
#[test]
fn a_record_is_checked_with_the_prefixes_of_the_data_or_said_not_to_be() {
    let dir = tripletrail_testdir::tempdir("data-shapes-prefixes");
    let base = start(&dir);
    update(
        &base,
        r#"PREFIX ex: <https://example.org/rail#> PREFIX sh: <http://www.w3.org/ns/shacl#>
        PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> PREFIX owl: <http://www.w3.org/2002/07/owl#>
        INSERT DATA {
          ex:onto a owl:Ontology ;
            sh:declare [ sh:prefix "ex" ; sh:namespace "https://example.org/rail#"^^xsd:anyURI ] .
          ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ;
            sh:property [ sh:path ex:maxSpeed ; sh:maxInclusive 250 ] ;
            sh:sparql [ sh:prefixes ex:onto ; sh:message "Ends before it starts" ;
              sh:select "SELECT $this WHERE { $this ex:kmFrom ?a ; ex:kmTo ?b FILTER(?b <= ?a) }" ] .
          ex:T1 a ex:Track ; ex:maxSpeed 120 ; ex:kmFrom 1.0 ; ex:kmTo 2.5 . }"#,
    );
    let found = violations(&base);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["constraint"], "sh:maxInclusive");
    assert_eq!(found[0]["key"], "maxSpeed");

    // "Validate before and after" on the Shapes page runs too: at 100 km/h the track breaks it.
    let r = ureq::post(&format!(
        "{base}/$/datasets/kg/shapes/edit?dry=true&validate=true"
    ))
    .set("Content-Type", "application/json")
    .send_string(
        r#"{"changes":[{"shape":"https://example.org/rail#TrackShape",
            "path":"https://example.org/rail#maxSpeed","constraint":"maxInclusive","value":100}]}"#,
    )
    .unwrap();
    let answer: serde_json::Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    let new = answer["validation"]["newResults"].as_array().unwrap();
    assert_eq!(new.len(), 1, "{answer}");

    // The whole set as Turtle holds the declaration: it compiles elsewhere too.
    let turtle = ureq::get(&format!("{base}/$/datasets/kg/shapes"))
        .set("Accept", "text/turtle")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    let mut graph = tripletrail::oxigraph::model::Graph::new();
    for q in tripletrail::oxigraph::io::RdfParser::from_format(RdfFormat::Turtle)
        .for_slice(turtle.as_bytes())
    {
        graph.insert(&tripletrail::oxigraph::model::Triple::from(q.unwrap()));
    }
    tripletrail::shacl::Shapes::compile(&graph).unwrap();

    update(
        &base,
        "DELETE WHERE { ?o <http://www.w3.org/ns/shacl#declare> ?d }",
    );
    let found = violations(&base);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["constraint"], "notChecked");
    let message = found[0]["message"].as_str().unwrap();
    assert!(message.contains("unknown prefix ex:"), "{message}");
}

/// A generated shape reports nothing on the data it was made from, also for codes that only
/// records past its sample of 200 have (#2421).
#[test]
fn a_generated_shape_reports_no_rarer_code() {
    let dir = tripletrail_testdir::tempdir("data-shapes-codes");
    let base = start(&dir);
    let valves: String = (0..1000)
        .map(|i| {
            let status = match i {
                700 | 800 | 900 => "broken",
                _ => ["used", "unused", "planned"][i % 3],
            };
            format!("<urn:v:{i:04}> a <urn:Valve> ; <urn:status> \"{status}\" .\n")
        })
        .collect();
    update(&base, &format!("INSERT DATA {{ {valves} }}"));
    let r = ureq::post(&format!(
        "{base}/$/datasets/kg/shapes/edit?dry=true&validate=true"
    ))
    .set("Content-Type", "application/json")
    .send_string(
        r#"{"changes":[{"shape":"http://example.com/StationShape",
            "path":"http://example.com/name","constraint":"minCount","value":1}]}"#,
    )
    .unwrap();
    let answer: serde_json::Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    assert_eq!(answer["validation"]["before"], 0, "{answer}");
    assert_eq!(answer["validation"]["after"], 0, "{answer}");
}
