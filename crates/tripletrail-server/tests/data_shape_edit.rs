//! A shape that a graph of the data holds, changed where it is (#1512): `GET` and `PATCH
//! /{ds}/data-shape`.

use serde_json::{Value, json};
use std::path::Path;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// A shape with nested blank nodes and triples the editor does not show, and one that shares
/// the property shape `ex:NameShape` with it; one shape in two graphs.
const DATA: &str = r##"@prefix ex: <http://example.com/> .
    @prefix sh: <http://www.w3.org/ns/shacl#> .
    @prefix tts: <http://w3id.org/tripletrail/shapes#> .
    @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
    ex:s1 a ex:Station ; ex:name "One" ; ex:code "A" .
    ex:p1 a ex:Platform ; ex:name "P" .
    GRAPH <urn:model> {
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:color "#123456" ;
            ex:note [ ex:by "someone" ; ex:on "2026-12-01" ] ;
            sh:property ex:NameShape ,
                [ sh:path ex:code ; sh:in ( "A" "B" ) ; ex:source "the handbook" ] .
        ex:PlatformShape a sh:NodeShape ; sh:targetClass ex:Platform ; sh:property ex:NameShape .
        ex:NameShape sh:path ex:name ; sh:name "Name" ; sh:minCount 1 .
        ex:Twice a sh:NodeShape ; sh:targetClass ex:Twice .
    }
    GRAPH <urn:other> { ex:Twice sh:name "Twice" ; a sh:NodeShape . }"##;

const SHAPE: &str = "http://example.com/StationShape";

fn start(dir: &Path, auth: Option<std::path::PathBuf>) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            auth_config: auth,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// The status, the `ETag` and the body.
fn answer(r: Result<ureq::Response, ureq::Error>) -> (u16, Option<String>, String) {
    match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (
            r.status(),
            r.header("ETag").map(str::to_owned),
            r.into_string().unwrap_or_default(),
        ),
        Err(e) => panic!("{e}"),
    }
}

fn get(base: &str, shape: &str, key: Option<&str>) -> (u16, Option<String>, Value) {
    let mut r = ureq::get(&format!("{base}/kg/data-shape")).query("shape", shape);
    if let Some(key) = key {
        r = r.set("X-API-Key", key);
    }
    let (status, tag, body) = answer(r.call());
    (
        status,
        tag,
        serde_json::from_str(&body).unwrap_or(json!(body)),
    )
}

fn patch(
    base: &str,
    shape: &str,
    changes: Value,
    tag: Option<&str>,
    key: Option<&str>,
) -> (u16, String) {
    let mut r = ureq::request("PATCH", &format!("{base}/kg/data-shape")).query("shape", shape);
    if let Some(tag) = tag {
        r = r.set("If-Match", tag);
    }
    if let Some(key) = key {
        r = r.set("X-API-Key", key);
    }
    // An object is the whole body; a list, its changes.
    let body = if changes.is_object() {
        changes
    } else {
        json!({ "changes": changes })
    };
    let (status, _, body) = answer(r.send_string(&body.to_string()));
    (status, body)
}

fn graph(base: &str, graph: &str) -> String {
    ureq::get(&format!("{base}/kg/data"))
        .query("graph", graph)
        .set("Accept", "application/n-triples")
        .call()
        .unwrap()
        .into_string()
        .unwrap()
}

fn update(base: &str, update: &str) {
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(update)
        .unwrap();
}

#[test]
fn a_change_is_written_to_the_shape_s_graph() {
    let dir = tripletrail_testdir::tempdir("data-shape-edit");
    let base = start(&dir, None);
    let (status, tag, v) = get(&base, SHAPE, None);
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["graphs"], json!(["urn:model"]));
    assert_eq!(v["editable"], json!(true), "{v}");
    assert_eq!(
        v["shared"],
        json!([{"path": "http://example.com/name", "with": ["http://example.com/PlatformShape"]}])
    );
    // Without a shape, all of them, each as it is answered alone.
    let all: Value = serde_json::from_str(
        &ureq::get(&format!("{base}/kg/data-shape"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(all["shapes"].as_array().unwrap().len(), 3, "{all}");
    assert!(all["shapes"].as_array().unwrap().contains(&v), "{all}");
    assert_eq!(v["etag"].as_str(), tag.as_deref());
    let before = graph(&base, "urn:model");
    let (status, body) = patch(
        &base,
        SHAPE,
        json!([
            {"shape": SHAPE, "setting": "color", "value": "#654321"},
            {"shape": SHAPE, "path": "http://example.com/code", "setting": "name", "value": "Code"},
            {"shape": SHAPE, "path": "http://example.com/code", "constraint": "in", "value": ["A", "B", "C"]},
        ]),
        tag.as_deref(),
        None,
    );
    assert_eq!(status, 200, "{body}");
    let after = graph(&base, "urn:model");
    assert!(after.contains("\"#654321\"") && !after.contains("\"#123456\""));
    assert!(after.contains("\"C\"") && after.contains("\"Code\""));
    // What the editor does not show, and what belongs to other shapes, is as it was.
    let lines = |s: &str, what: &str| {
        let mut l: Vec<String> = s
            .lines()
            .filter(|l| l.contains(what))
            .map(str::to_owned)
            .collect();
        l.sort();
        l
    };
    for kept in [
        "handbook",
        "someone",
        "2026-12-01",
        "/note>",
        "NameShape",
        "PlatformShape",
        "Twice",
    ] {
        assert!(!lines(&before, kept).is_empty(), "{kept}");
        assert_eq!(lines(&before, kept), lines(&after, kept), "{kept}");
    }
    // One list of values, whole: the old one's cells are gone.
    assert_eq!(lines(&after, "#first>").len(), 3, "{after}");
    assert_eq!(lines(&after, "#rest>").len(), 3, "{after}");

    // The readers read it at once, and the own set has nothing.
    let map = ureq::get(&format!("{base}/$/datasets/kg/shapes?reader=map"))
        .set("Accept", "application/n-triples")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(map.contains("\"#654321\""), "{map}");
    let files: Value = serde_json::from_str(
        &ureq::get(&format!("{base}/$/datasets/kg/shapes/files"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(files["version"], Value::Null, "{files}");

    // The tag it was read with is of the shape as it was: refused, with nothing written.
    let (status, body) = patch(
        &base,
        SHAPE,
        json!([{"shape": SHAPE, "setting": "color", "value": "#000000"}]),
        tag.as_deref(),
        None,
    );
    assert_eq!(status, 412, "{body}");
    assert_eq!(after, graph(&base, "urn:model"));
    // A write elsewhere is no change of the shape.
    let (_, tag, _) = get(&base, SHAPE, None);
    update(
        &base,
        "INSERT DATA { GRAPH <urn:model> { <urn:x> <urn:y> 1 } }",
    );
    assert_eq!(get(&base, SHAPE, None).1, tag);
    // Setting what is there already writes nothing.
    let same = json!([{"shape": SHAPE, "setting": "color", "value": "#654321"}]);
    let (status, body) = patch(&base, SHAPE, same, tag.as_deref(), None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["removed"],
        json!(0)
    );
}

#[test]
fn what_other_shapes_share_or_the_graph_lacks_is_refused() {
    let dir = tripletrail_testdir::tempdir("data-shape-refused");
    let base = start(&dir, None);
    let before = graph(&base, "urn:model");
    let refused = |shape: &str, changes: Value, code: u16, says: &str| {
        let (status, body) = patch(&base, shape, changes, None, None);
        assert_eq!(status, code, "{body}");
        assert!(body.contains(says), "{body}");
        assert_eq!(before, graph(&base, "urn:model"));
    };
    let on = |path: &str, value: &str| json!([{"shape": SHAPE, "path": format!("http://example.com/{path}"), "setting": "name", "value": value}]);
    // A property shape another shape has too: changed or added to, both would change.
    refused(SHAPE, on("name", "N"), 409, "PlatformShape");
    refused(
        SHAPE,
        json!([{"shape": SHAPE, "path": "http://example.com/name", "setting": "order", "value": 3}]),
        409,
        "PlatformShape",
    );
    refused(SHAPE, on("none", "N"), 409, "own set");
    refused(
        SHAPE,
        json!([{"shape": SHAPE, "setting": "color", "value": "no colour"}]),
        422,
        "colour",
    );
    refused(
        SHAPE,
        json!([{"shape": "http://example.com/PlatformShape", "setting": "color", "value": "#000000"}]),
        400,
        "each of this shape",
    );
    refused(SHAPE, json!([]), 400, "changes");
    // A shape in two graphs is read, not changed.
    let twice = "http://example.com/Twice";
    refused(
        twice,
        json!([{"shape": twice, "setting": "color", "value": "#000000"}]),
        409,
        "several graphs",
    );
    let (status, tag, v) = get(&base, twice, None);
    assert_eq!((status, tag), (200, None));
    assert_eq!(v["graphs"], json!(["urn:model", "urn:other"]));
    assert_eq!(v["editable"], json!(false));
    assert_eq!(get(&base, "http://example.com/None", None).0, 404);
    let r = ureq::post(&format!("{base}/kg/data-shape")).send_string("{}");
    assert_eq!(answer(r).0, 405);
}

#[test]
fn a_shape_in_the_default_graph_is_changed_there() {
    let dir = tripletrail_testdir::tempdir("data-shape-default");
    let base = start(&dir, None);
    let shape = "http://example.com/OperatorShape";
    update(
        &base,
        "PREFIX sh: <http://www.w3.org/ns/shacl#> INSERT DATA { \
         <http://example.com/OperatorShape> a sh:NodeShape ; sh:targetClass <http://example.com/Operator> }",
    );
    let (_, tag, v) = get(&base, shape, None);
    assert_eq!(v["graphs"], json!([null]));
    let named = json!([{"shape": shape, "setting": "name", "value": "Operator", "lang": "en"}]);
    let (status, body) = patch(&base, shape, named, tag.as_deref(), None);
    assert_eq!(status, 200, "{body}");
    let nt = ureq::get(&format!("{base}/kg/data?default"))
        .set("Accept", "application/n-triples")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(nt.contains("\"Operator\"@en"), "{nt}");
}

#[test]
fn a_caller_changes_only_what_its_grants_let_it() {
    use tripletrail_server::auth::{sha256, to_hex};
    let dir = tripletrail_testdir::tempdir("data-shape-grants");
    std::fs::write(
        dir.join("kg.ttl"),
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> . @prefix ex: <http://example.org/> .
         ex:R a sg:Policy ; sg:group \"readers\" ; sg:readAllGraphs true .
         ex:W a sg:Policy ; sg:group \"writers\" ; sg:readAllGraphs true ; sg:writeGraph <urn:model> .
         ex:O a sg:Policy ; sg:group \"others\" ; sg:readAllGraphs true ; sg:writeGraph <urn:other> .
         ex:A a sg:Policy ; sg:group \"adders\" ; sg:readAllGraphs true ; sg:appendGraph <urn:model> .
         ex:B a sg:Policy ; sg:group \"blind\" ; sg:readGraph <urn:other> ; sg:writeGraph <urn:other> .",
    )
    .unwrap();
    let keys: Vec<Value> = ["readers", "writers", "others", "adders", "blind"]
        .iter()
        .map(|g| {
            let hash = to_hex(&sha256(g.as_bytes()));
            json!({"sha256": hash, "agent": format!("https://example.org/{g}"), "groups": [g]})
        })
        .collect();
    let guard = json!({"auth": {"apiKeys": keys}, "datasets": {"kg": {"policies": ["kg.ttl"]}}});
    std::fs::write(dir.join("guard.json"), guard.to_string()).unwrap();
    let base = start(&dir, Some(dir.join("guard.json")));
    let color = |v: &str| json!([{"shape": SHAPE, "setting": "color", "value": v}]);
    for (key, says) in [
        ("readers", "Writing here needs"),
        ("others", "You may not write the graph urn:model"),
        ("adders", "You may only add to the graph urn:model"),
    ] {
        let (status, _, v) = get(&base, SHAPE, Some(key));
        assert_eq!(status, 200, "{key}: {v}");
        assert_eq!(v["editable"], json!(false), "{key}: {v}");
        assert!(v["reason"].as_str().unwrap().contains(says), "{key}: {v}");
        let (status, body) = patch(&base, SHAPE, color("#000000"), None, Some(key));
        assert_eq!(status, 403, "{key}: {body}");
    }
    // Adding without taking anything away is what an append grant is for.
    let add = json!([{"shape": SHAPE, "setting": "minZoom", "value": 9}]);
    let (status, body) = patch(&base, SHAPE, add, None, Some("adders"));
    assert_eq!(status, 200, "{body}");
    // A graph the caller may not read holds no shape for it.
    assert_eq!(get(&base, SHAPE, Some("blind")).0, 404);
    assert_eq!(
        patch(&base, SHAPE, color("#000000"), None, Some("blind")).0,
        404
    );
    // Of a shape in two graphs it sees the one it reads, which it may change.
    let twice = "http://example.com/Twice";
    let (_, _, v) = get(&base, twice, Some("blind"));
    assert_eq!(v["graphs"], json!(["urn:other"]));
    let (_, tag, v) = get(&base, SHAPE, Some("writers"));
    assert_eq!(v["editable"], json!(true), "{v}");
    let (status, body) = patch(
        &base,
        SHAPE,
        color("#000000"),
        tag.as_deref(),
        Some("writers"),
    );
    assert_eq!(status, 200, "{body}");
}

#[test]
fn a_property_shape_is_added_to_the_shape_s_graph() {
    let dir = tripletrail_testdir::tempdir("data-shape-property");
    let base = start(&dir, None);
    let before = graph(&base, "urn:model");
    let height = "http://example.com/height";
    let decimal = "http://www.w3.org/2001/XMLSchema#decimal";
    // Added, and set further in the same commit (#1647).
    let (_, tag, _) = get(&base, SHAPE, None);
    let body = json!({
        "properties": [{ "shape": SHAPE, "path": height, "datatype": decimal, "name": "Height" }],
        "changes": [{ "shape": SHAPE, "path": height, "constraint": "maxCount", "value": 1 }],
    });
    let (status, text) = patch(&base, SHAPE, body.clone(), tag.as_deref(), None);
    assert_eq!(status, 200, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (&answer["removed"], &answer["added"]),
        (&json!(0), &json!(5))
    );
    let now = graph(&base, "urn:model");
    assert_eq!(now.lines().count(), before.lines().count() + 5);
    assert!(now.contains(height) && now.contains(decimal) && now.contains("\"Height\""));
    // The readers have it, and the own set was not made.
    let outline: Value = ureq::get(&format!("{base}/$/datasets/kg/shapes/outline"))
        .call()
        .unwrap()
        .into_string()
        .map(|t| serde_json::from_str(&t).unwrap())
        .unwrap();
    let shape = outline["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["iri"] == SHAPE)
        .unwrap();
    assert_eq!(shape["layer"], "data");
    let paths = shape["properties"].as_array().unwrap();
    assert!(paths.iter().any(|p| p["path"] == height), "{shape}");

    // Refused: twice, after someone else's change, on another shape, a deletion, two kinds of
    // value, a shape in several graphs. Nothing is written.
    let property = |more: Value| {
        let mut p = json!({ "shape": SHAPE, "path": "http://example.com/new" });
        p.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        json!({ "properties": [p] })
    };
    let twice = "http://example.com/Twice";
    for (shape, body, tag, wanted) in [
        (SHAPE, body, None, 409),
        (SHAPE, property(json!({})), tag.as_deref(), 412),
        (SHAPE, property(json!({ "shape": twice })), None, 400),
        (SHAPE, property(json!({ "delete": true })), None, 400),
        (
            SHAPE,
            property(json!({ "class": height, "datatype": decimal })),
            None,
            400,
        ),
        (SHAPE, property(json!({ "path": null })), None, 400),
        (SHAPE, json!({ "properties": [] }), None, 400),
        (SHAPE, json!({ "properties": "x" }), None, 400),
        (twice, property(json!({ "shape": twice })), None, 409),
    ] {
        let (status, text) = patch(&base, shape, body.clone(), tag, None);
        assert_eq!(status, wanted, "{body}: {text}");
    }
    assert_eq!(graph(&base, "urn:model"), now);
}
