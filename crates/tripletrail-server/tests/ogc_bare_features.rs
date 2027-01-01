//! The collections of a caller who may not read every graph, of classes with many features
//! without a geometry of their own, whose shape has a computed way to one (#2661).

use serde_json::{Value, json};
use std::fmt::Write as _;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::auth::{sha256, to_hex};
use tripletrail_server::{Options, Server};

const ROOT: &str = "tripletrail:admin";

/// A feature takes its own geometry, or else that of one it lies within.
const SHAPES: &str = "@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:SiteShape a sh:NodeShape ; sh:targetClass ex:Site ; tts:geometry ex:own, ex:within .
ex:RoomShape a sh:NodeShape ; sh:targetClass ex:Room ; tts:geometry ex:own, ex:within .
ex:DeskShape a sh:NodeShape ; sh:targetClass ex:Desk ; tts:geometry ex:own, ex:within .
ex:DepotShape a sh:NodeShape ; sh:targetClass ex:Depot ; tts:geometry ex:own, ex:within .
ex:own sh:order 1 ; sh:path ( geo:hasGeometry geo:asWKT ) .
ex:within sh:order 2 ; sh:path ( geo:sfWithin geo:hasGeometry geo:asWKT ) .
";

/// Overlapping areas of two classes, and more features than are named in a query: those of one
/// class have no geometry at all, those of the other say what they lie within, as all desks
/// do. The depots are in a graph that the caller may not read.
fn data() -> String {
    let mut out = String::from(
        "@prefix ex: <http://example.com/> .
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .
         GRAPH <urn:private> { ex:d a ex:Depot ; geo:hasGeometry ex:dg .
           ex:dg geo:asWKT \"POINT(1 2)\"^^geo:wktLiteral . }
         GRAPH <urn:open> {\n",
    );
    for (class, name) in [("Site", "s"), ("Room", "r")] {
        for i in 0..400 {
            let x = f64::from(i) / 1e4;
            writeln!(
                out,
                "ex:{name}{i} a ex:{class} ; geo:hasGeometry ex:{name}g{i} . ex:{name}g{i} geo:asWKT \
                 \"POLYGON(({x} 0, 1 0, 1 1, {x} 1, {x} 0))\"^^geo:wktLiteral ."
            )
            .unwrap();
        }
    }
    for i in 0..1_100 {
        writeln!(
            out,
            "ex:bare{i} a ex:Site . ex:in{i} a ex:Room ; geo:sfWithin ex:r1 . ex:desk{i} a ex:Desk ; geo:sfWithin ex:r1 ."
        )
        .unwrap();
    }
    out.push('}');
    out
}

fn call(base: &str, key: &str, method: &str, path: &str) -> ureq::Request {
    ureq::request(method, &format!("{base}/{path}")).set("Authorization", &format!("Bearer {key}"))
}

fn answer(r: Result<ureq::Response, ureq::Error>) -> (u16, Value) {
    let r = match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let status = r.status();
    let text = r.into_string().unwrap();
    (status, serde_json::from_str(&text).unwrap_or(text.into()))
}

fn listed(base: &str, key: &str) -> Vec<String> {
    let (status, list) = answer(call(base, key, "GET", "kg/ogc/collections?f=json").call());
    assert_eq!(status, 200, "{list}");
    let mut ids: Vec<String> = list["collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    ids
}

#[test]
fn a_class_with_many_features_without_a_geometry_is_listed() {
    let dir = tripletrail_testdir::tempdir("ogc-bare-features");
    std::fs::write(
        dir.join("kg.ttl"),
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> . @prefix ex: <http://example.org/> .
         ex:O a sg:Policy ; sg:group \"open\" ; sg:readGraph <urn:open> .",
    )
    .unwrap();
    let keys: Vec<Value> = ["open", ROOT]
        .iter()
        .map(|g| {
            let hash = to_hex(&sha256(g.as_bytes()));
            json!({"sha256": hash, "agent": format!("https://example.org/{g}"), "groups": [g]})
        })
        .collect();
    let guard = json!({"auth": {"apiKeys": keys}, "datasets": {"kg": {"policies": ["kg.ttl"]}}});
    std::fs::write(dir.join("guard.json"), guard.to_string()).unwrap();
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::TriG, data().as_bytes()).unwrap();
    let options = Options {
        threads: 2,
        auth_config: Some(dir.join("guard.json")),
        location: Some(dir.join("data")),
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", [("kg".to_owned(), engine)], options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let put = call(&base, ROOT, "PUT", "$/datasets/kg/shapes/files/own.ttl").send_string(SHAPES);
    assert!(answer(put).0 < 300);

    // Without memory for the computed way, the class that has no other is left out, and nothing
    // says that there are more. Mostly the first way tells.
    tripletrail::set_query_memory(1);
    assert_eq!(listed(&base, "open"), ["Room", "Site"]);
    // That answer is not kept: with memory, the class is there without a write in between. The
    // class of which the caller may read no feature never is.
    tripletrail::set_query_memory(8 << 20);
    assert_eq!(listed(&base, "open"), ["Desk", "Room", "Site"]);
}
