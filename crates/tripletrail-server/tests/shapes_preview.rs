//! What validation would say with unsaved shape changes (#1165): `POST
//! /$/datasets/{name}/shapes/edit?dry=true&validate=true` answers the results that are new and
//! gone, by shape, and saves nothing; `shape=` validates one node shape, `graph=` and
//! `inferred=true` choose the data; it reads under the dataset's limits, and only for the
//! dataset's admins, who read all of it.

use serde_json::{Value, json};
use std::path::Path;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::NamedNode;
use tripletrail_server::auth::{sha256, to_hex};
use tripletrail_server::{Options, Server};

const EX: &str = "http://example.com/";

fn hash(key: &str) -> String {
    to_hex(&sha256(key.as_bytes()))
}

/// A server with dataset `kg`: stations in the default graph (one without a code), a
/// station without a code in `urn:g:west`, and a depot (a subclass of station by RDFS) in
/// `urn:g:depots`. Keys: `admin`, and `reader` who may read `urn:g:west` only.
fn start(dir: &Path, entail: bool) -> String {
    start_with(dir, entail, None)
}

fn start_with(dir: &Path, entail: bool, limits: Option<&str>) -> String {
    let limits = limits.map(|l| {
        let path = dir.join("limits.json");
        std::fs::write(&path, l).unwrap();
        path
    });
    let config = format!(
        r#"{{"auth": {{"apiKeys": [
            {{"sha256": "{}", "agent": "https://example.org/people/admin", "groups": ["tripletrail:admin"]}},
            {{"sha256": "{}", "agent": "https://example.org/people/reader", "groups": ["readers"]}}
        ]}}}}"#,
        hash("admin"),
        hash("reader"),
    );
    std::fs::write(dir.join("guard.json"), config).unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::TriG,
            br#"@prefix ex: <http://example.com/> .
                @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
                ex:s1 a ex:Station ; ex:code "S1" ; ex:name "One" .
                ex:s2 a ex:Station ; ex:name "Two" .
                ex:o1 a ex:Operator ; ex:name "Op" .
                ex:Depot rdfs:subClassOf ex:Station .
                <urn:g:west> { ex:w1 a ex:Station ; ex:name "West" . }
                <urn:g:depots> { ex:d1 a ex:Depot ; ex:name "Depot" . }"#
                .as_slice(),
        )
        .unwrap();
    if entail {
        engine
            .set_rdfs_entailment(Some(NamedNode::new_unchecked("urn:g:entailed")))
            .unwrap();
    }
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            auth_config: Some(dir.join("guard.json")),
            limits,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn call(method: &str, url: &str, key: &str, body: Option<&Value>) -> (u16, Value) {
    let request = ureq::request(method, url).set("Authorization", &format!("Bearer {key}"));
    let result = match body {
        Some(b) => request
            .set("Content-Type", "application/json")
            .send_string(&b.to_string()),
        None => request.call(),
    };
    match result {
        Ok(r) | Err(ureq::Error::Status(_, r)) => {
            let status = r.status();
            let text = r.into_string().unwrap();
            (
                status,
                serde_json::from_str(&text).unwrap_or(Value::String(text)),
            )
        }
        Err(e) => panic!("{e}"),
    }
}

/// The dataset's own set: a station shape and an operator shape, checking only names.
fn own_set(base: &str) {
    let file = format!(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix ex: <{EX}> .\n\
         ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ;\n\
           sh:property [ sh:path ex:name ; sh:minCount 1 ] , [ sh:path ex:code ] .\n\
         ex:OperatorShape a sh:NodeShape ; sh:targetClass ex:Operator ;\n\
           sh:property [ sh:path ex:name ; sh:minCount 1 ] , [ sh:path ex:code ] .\n"
    );
    let (status, answer) = call(
        "PUT",
        &format!("{base}/$/datasets/kg/shapes/files"),
        "admin",
        Some(&json!({ "files": { "shapes.ttl": file } })),
    );
    assert_eq!(status, 200, "{answer}");
}

/// `minCount 1` on the code of each of `shapes`.
fn codes_required(shapes: &[&str]) -> Value {
    let changes: Vec<Value> = shapes
        .iter()
        .map(|s| {
            json!({ "shape": format!("{EX}{s}"), "path": format!("{EX}code"),
                    "constraint": "minCount", "value": 1 })
        })
        .collect();
    json!({ "changes": changes })
}

fn preview(base: &str, query: &str, body: &Value) -> (u16, Value) {
    call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit?dry=true&validate=true{query}"),
        "admin",
        Some(body),
    )
}

/// The focus nodes of the new results.
fn new_focus(answer: &Value) -> Vec<String> {
    let mut v: Vec<String> = answer["validation"]["newResults"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["focus"].as_str().unwrap().replace(EX, ""))
        .collect();
    v.sort();
    v
}

#[test]
fn a_dry_edit_says_what_validation_would_find_and_saves_nothing() {
    let dir = tripletrail_testdir::tempdir("shapes-preview");
    let base = start(&dir, false);
    own_set(&base);
    let outline = || {
        call(
            "GET",
            &format!("{base}/$/datasets/kg/shapes/outline"),
            "admin",
            None,
        )
        .1
    };
    let before = outline();

    // Codes required on stations: s2, in the default graph, has none.
    let (status, answer) = preview(&base, "", &codes_required(&["StationShape"]));
    assert_eq!(status, 200, "{answer}");
    let v = &answer["validation"];
    assert_eq!(v["status"], "done", "{v}");
    assert_eq!(v["new"], 1, "{v}");
    assert_eq!(v["gone"], 0, "{v}");
    assert_eq!(new_focus(&answer), ["s2"]);
    let r = &v["newResults"][0];
    assert_eq!(r["path"], format!("{EX}code"));
    assert_eq!(
        r["component"],
        "http://www.w3.org/ns/shacl#MinCountConstraintComponent"
    );
    assert_eq!(v["newByShape"][0]["results"], 1, "{v:#}");
    assert_eq!(answer["changed"], json!(["shapes.ttl"]));
    // Nothing saved: the same version, and the same preview again.
    assert_eq!(outline()["version"], before["version"]);
    assert_eq!(outline()["shapes"], before["shapes"]);
    assert_eq!(
        preview(&base, "", &codes_required(&["StationShape"])).1["validation"]["new"],
        1
    );

    // Gone: the code required and saved, then its removal previewed.
    let (status, saved) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit"),
        "admin",
        Some(&codes_required(&["StationShape"])),
    );
    assert_eq!(status, 200, "{saved}");
    let removal = json!({ "changes": [{ "shape": format!("{EX}StationShape"),
        "path": format!("{EX}code"), "constraint": "minCount", "value": null }] });
    let (status, answer) = preview(&base, "", &removal);
    assert_eq!(status, 200, "{answer}");
    let v = &answer["validation"];
    assert_eq!(
        (v["new"].clone(), v["gone"].clone()),
        (json!(0), json!(1)),
        "{v}"
    );
    assert_eq!(v["goneResults"][0]["focus"], format!("{EX}s2"), "{v}");
    assert_eq!(v["goneByShape"][0]["results"], 1, "{v}");

    // validate=true is a preview: without dry=true it is refused, and nothing is saved.
    let (status, _) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit?validate=true"),
        "admin",
        Some(&removal),
    );
    assert_eq!(status, 400);
}

#[test]
fn one_shape_and_chosen_graphs_are_validated() {
    let dir = tripletrail_testdir::tempdir("shapes-preview-scope");
    let base = start(&dir, true);
    own_set(&base);
    let both = codes_required(&["StationShape", "OperatorShape"]);
    // Both shapes: s2 and the operator o1 lack a code.
    let (_, answer) = preview(&base, "", &both);
    assert_eq!(new_focus(&answer), ["o1", "s2"], "{answer}");
    // shape= one of them.
    let (status, answer) = preview(
        &base,
        &format!("&shape={}", urlencode(&format!("{EX}OperatorShape"))),
        &both,
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(new_focus(&answer), ["o1"]);
    let (status, _) = preview(&base, "&shape=http%3A%2F%2Fexample.com%2FNope", &both);
    assert_eq!(status, 404);
    // graph=: the west graph alone, then with the default graph.
    let (_, answer) = preview(&base, "&graph=urn%3Ag%3Awest", &both);
    assert_eq!(new_focus(&answer), ["w1"], "{answer}");
    let (_, answer) = preview(&base, "&graph=urn%3Ag%3Awest&graph=default", &both);
    assert_eq!(new_focus(&answer), ["o1", "s2", "w1"]);
    assert_eq!(preview(&base, "&graph=urn%3Ag%3Anone", &both).0, 404);
    // inferred=true: the depot is a station by RDFS entailment only.
    let (_, answer) = preview(&base, "&graph=urn%3Ag%3Adepots", &both);
    assert_eq!(new_focus(&answer), Vec::<String>::new(), "{answer}");
    let (status, answer) = preview(&base, "&graph=urn%3Ag%3Adepots&inferred=true", &both);
    assert_eq!(status, 200, "{answer}");
    assert_eq!(new_focus(&answer), ["d1"], "{answer}");
}

#[test]
fn without_a_kept_entailment_inferred_is_refused() {
    let dir = tripletrail_testdir::tempdir("shapes-preview-no-entailment");
    let base = start(&dir, false);
    own_set(&base);
    let (status, answer) = preview(&base, "&inferred=true", &codes_required(&["StationShape"]));
    assert_eq!(status, 400, "{answer}");
    assert!(answer.to_string().contains("entailment"), "{answer}");
}

#[test]
fn a_caller_who_reads_part_of_the_data_gets_no_preview() {
    let dir = tripletrail_testdir::tempdir("shapes-preview-reader");
    let base = start(&dir, false);
    own_set(&base);
    let (status, answer) = call(
        "PUT",
        &format!("{base}/$/access/datasets/kg/policies"),
        "admin",
        Some(&json!({ "id": "urn:p:west", "groups": ["readers"], "readGraphs": ["urn:g:west"] })),
    );
    assert_eq!(status, 200, "{answer}");
    // The reader reads the west graph...
    let (status, _) = call(
        "GET",
        &format!("{base}/kg/query?query=ASK%7B%3Fs%3Fp%3Fo%7D"),
        "reader",
        None,
    );
    assert_eq!(status, 200);
    // ...and gets no results of the rest from a preview: it is for the dataset's admins.
    let (status, answer) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit?dry=true&validate=true"),
        "reader",
        Some(&codes_required(&["StationShape"])),
    );
    assert_eq!(status, 403, "{answer}");
    assert!(!answer.to_string().contains("s2"), "{answer}");
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[test]
fn a_union_of_graphs_is_copied_within_the_memory_limit() {
    let dir = tripletrail_testdir::tempdir("shapes-preview-memory");
    // A quarter of 2,400 bytes at 200 bytes a quad: 3 quads may be copied.
    let base = start_with(
        &dir,
        false,
        Some(r#"{"datasets": {"kg": {"maxMemory": 2400}}}"#),
    );
    own_set(&base);
    let body = codes_required(&["StationShape"]);
    // One graph is validated in place, whatever its size.
    let (status, answer) = preview(&base, "&graph=default", &body);
    assert_eq!(status, 200, "{answer}");
    assert_eq!(new_focus(&answer), ["s2"], "{answer}");
    let (_, answer) = preview(&base, "&graph=urn:g:west", &body);
    assert_eq!(new_focus(&answer), ["w1"], "{answer}");
    // West and depots are copied, 4 quads: refused, nothing copied.
    let (status, answer) = preview(&base, "&graph=urn:g:west&graph=urn:g:depots", &body);
    assert_eq!(status, 200, "{answer}");
    let v = &answer["validation"];
    assert_eq!(v["status"], "failed", "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("more than 3 quads"),
        "{v}"
    );
    // With the default graph, larger than the budget, by id in a fork: only west is copied.
    let (_, answer) = preview(&base, "&graph=default&graph=urn:g:west", &body);
    assert_eq!(answer["validation"]["status"], "done", "{answer}");
    assert_eq!(new_focus(&answer), ["s2", "w1"], "{answer}");
}

#[test]
fn without_changes_the_shapes_are_validated_as_they_are() {
    let dir = tripletrail_testdir::tempdir("shapes-preview-current");
    let base = start(&dir, false);
    own_set(&base);
    // The own set asks a name of stations and operators: all have one, so nothing.
    let (status, answer) = preview(&base, "", &json!({ "changes": [] }));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["current"], true, "{answer}");
    assert_eq!(answer["changed"], json!([]));
    assert_eq!(answer["validation"]["after"], 0, "{answer}");
    // Saved with codes required: s2 and o1 lack one, listed as the shapes' results now.
    let (status, saved) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit"),
        "admin",
        Some(&codes_required(&["StationShape", "OperatorShape"])),
    );
    assert_eq!(status, 200, "{saved}");
    let (_, answer) = preview(&base, "", &json!({}));
    assert_eq!(answer["validation"]["after"], 2, "{answer}");
    assert_eq!(new_focus(&answer), ["o1", "s2"], "{answer}");
    // One shape.
    let (_, answer) = preview(
        &base,
        &format!("&shape={}", urlencode(&format!("{EX}OperatorShape"))),
        &json!({}),
    );
    assert_eq!(new_focus(&answer), ["o1"], "{answer}");
    assert_eq!(preview(&base, "&shape=urn:x:none", &json!({})).0, 404);
}

/// Values in a named graph are not missing to the generated shapes (#2027): those are made from
/// the graphs that are validated, and a value that is missing there is still reported when a
/// written shape asks for it.
#[test]
fn values_in_named_graphs_break_no_generated_shape() {
    let dir = tripletrail_testdir::tempdir("shapes-preview-named");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::TriG,
            br#"@prefix ex: <http://example.com/> .
                @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
                ex:A a ex:Cat ; rdfs:label "A" . ex:B a ex:Cat ; rdfs:label "B" .
                <urn:g> { ex:A ex:rank 1 . ex:B ex:rank 2 }
                <urn:h> { ex:C a ex:Cat }"#
                .as_slice(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            admin_token: Some("admin".to_owned()),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    for graphs in [
        "",
        "&graph=default&graph=urn:g",
        "&graph=urn:h",
        "&graph=default&graph=urn:g&graph=urn:h",
    ] {
        let (status, answer) = preview(&base, graphs, &json!({ "changes": [] }));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["validation"]["status"], "done", "{graphs}: {answer}");
        assert_eq!(answer["validation"]["new"], 0, "{graphs}: {answer}");
    }
    let written = "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://example.com/> .
        ex:CatShape a sh:NodeShape ; sh:targetClass ex:Cat ; sh:property [ sh:path ex:rank ; sh:minCount 1 ] .";
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/cat.ttl"))
        .set("Authorization", "Bearer admin")
        .send_string(written)
        .unwrap();
    let all = "&graph=default&graph=urn:g&graph=urn:h";
    let (_, answer) = preview(&base, all, &json!({ "changes": [] }));
    assert_eq!(new_focus(&answer), ["C"], "{answer}");
}
