//! Leaving the collections without a feature out of the OGC API's list (#2198): the setting
//! `emptyCollections`.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::auth::{sha256, to_hex};
use tripletrail_server::{Options, Server};

const ROOT: &str = "tripletrail:admin";

/// Two classes with a geometry; the data has a feature of one.
const SHAPES: &str = "@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:SiteShape a sh:NodeShape ; sh:targetClass ex:Site ;
    tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .
ex:DepotShape a sh:NodeShape ; sh:targetClass ex:Depot ;
    tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .
";

const DATA: &str = "@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
GRAPH <urn:private> {
  ex:a a ex:Site ; geo:hasGeometry ex:g . ex:g geo:asWKT \"POINT(1 2)\"^^geo:wktLiteral .
  ex:b a ex:Depot .
}
GRAPH <urn:open> { ex:c ex:name \"nothing on a map\" . }
";

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
    engine
}

/// Serves [`DATA`] with an administrator, a caller who reads everything and one who reads
/// `urn:open` alone.
fn serve(dir: &Path, engine: Engine, location: Option<PathBuf>) -> String {
    std::fs::write(
        dir.join("kg.ttl"),
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> . @prefix ex: <http://example.org/> .
         ex:A a sg:Policy ; sg:group \"all\" ; sg:readAllGraphs true .
         ex:O a sg:Policy ; sg:group \"open\" ; sg:readGraph <urn:open> .",
    )
    .unwrap();
    let keys: Vec<Value> = ["all", "open", ROOT]
        .iter()
        .map(|g| {
            let hash = to_hex(&sha256(g.as_bytes()));
            json!({"sha256": hash, "agent": format!("https://example.org/{g}"), "groups": [g]})
        })
        .collect();
    let guard = json!({"auth": {"apiKeys": keys}, "datasets": {"kg": {"policies": ["kg.ttl"]}}});
    std::fs::write(dir.join("guard.json"), guard.to_string()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location,
            auth_config: Some(dir.join("guard.json")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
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

/// The list for `key` is `expected` within 10 s: until it is known which collections have a
/// feature, all are listed.
fn lists(base: &str, key: &str, expected: &[&str]) {
    let mut ids = Vec::new();
    for _ in 0..500 {
        ids = listed(base, key);
        if ids == expected {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("{key}: {ids:?}, not {expected:?}");
}

fn set(base: &str, key: &str, value: &str) -> (u16, Value) {
    answer(
        call(base, key, "POST", "$/datasets/kg/empty-collections")
            .query("emptyCollections", value)
            .call(),
    )
}

fn update(base: &str, update: &str) {
    let r = call(base, ROOT, "POST", "kg/update")
        .set("Content-Type", "application/sparql-update")
        .send_string(update);
    let (status, text) = answer(r);
    assert!(status < 300, "{status} {text}");
}

#[test]
fn collections_without_a_feature_are_left_out_when_the_dataset_says_so() {
    let dir = tripletrail_testdir::tempdir("ogc-empty");
    let base = serve(&dir, engine(), Some(dir.join("data")));
    let put = call(&base, ROOT, "PUT", "$/datasets/kg/shapes/files/sites.ttl").send_string(SHAPES);
    assert!(answer(put).0 < 300);

    // Off by default.
    lists(&base, "all", &["Depot", "Site"]);
    let details = || answer(call(&base, ROOT, "GET", "$/datasets/kg").call()).1;
    assert_eq!(details()["emptyCollections"], true);

    // Only who administers the dataset sets it, to true or false.
    assert_eq!(set(&base, "all", "false").0, 403);
    assert_eq!(set(&base, ROOT, "no").0, 400);
    let none = call(&base, ROOT, "POST", "$/datasets/kg/empty-collections").call();
    assert_eq!(answer(none).0, 400);
    assert_eq!(
        set(&base, ROOT, "false"),
        (200, json!({"dataset": "kg", "emptyCollections": false}))
    );
    assert_eq!(details()["emptyCollections"], false);

    lists(&base, "all", &["Site"]);
    lists(&base, ROOT, &["Site"]);
    // The caller's own rights decide what is empty.
    lists(&base, "open", &[]);
    // The collection itself keeps answering.
    for path in ["kg/ogc/collections/Depot", "kg/ogc/collections/Depot/items"] {
        let (status, body) = answer(call(&base, "all", "GET", path).call());
        assert_eq!(status, 200, "{path}: {body}");
    }

    // A write that gives it a feature lists it, for those who may read that feature; one that
    // takes the last feature leaves the collection out.
    let depot = "<http://example.com/b> <http://www.opengis.net/ont/geosparql#hasGeometry> \
                 <http://example.com/h> . <http://example.com/h> \
                 <http://www.opengis.net/ont/geosparql#asWKT> \
                 \"POINT(3 4)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>";
    update(
        &base,
        &format!("INSERT DATA {{ GRAPH <urn:private> {{ {depot} }} }}"),
    );
    lists(&base, "all", &["Depot", "Site"]);
    lists(&base, "open", &[]);
    update(
        &base,
        &format!("DELETE DATA {{ GRAPH <urn:private> {{ {depot} }} }}"),
    );
    lists(&base, "all", &["Site"]);

    assert_eq!(set(&base, ROOT, "true").0, 200);
    lists(&base, "all", &["Depot", "Site"]);
}

#[test]
fn a_dataset_in_memory_without_a_location_cannot_keep_the_setting() {
    let dir = tripletrail_testdir::tempdir("ogc-empty-memory");
    let base = serve(&dir, engine(), None);
    assert_eq!(set(&base, ROOT, "false").0, 409);
}
