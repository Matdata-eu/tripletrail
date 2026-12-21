//! The shapes history (#1347, step 1 of #1105): every write of a dataset's shapes (a set put,
//! one file put or deleted, customise, an edit, a rollback, a pack installed or removed)
//! records a PROV-O activity, with who, when, the note, and the changed shapes and fields, in
//! the shapes folder's `history/`. `…/shapes/sparql` reads it as the graph
//! `urn:tripletrail:shapes:history`, and it survives a restart.

use serde_json::{Value, json};
use std::path::Path;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::auth::{sha256, to_hex};
use tripletrail_server::{Options, Server};

const EX: &str = "http://example.com/";
const ADMIN: &str = "https://example.org/people/admin";

fn start(dir: &Path) -> String {
    let config = format!(
        r#"{{"auth": {{"apiKeys": [
            {{"sha256": "{}", "agent": "{ADMIN}", "groups": ["tripletrail:admin"]}}
        ]}}}}"#,
        to_hex(&sha256(b"admin")),
    );
    std::fs::write(dir.join("guard.json"), config).unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            br#"@prefix ex: <http://example.com/> .
                ex:s1 a ex:Station ; ex:code "S1" ; ex:name "One" .
                ex:o1 a ex:Operator ; ex:name "Op" ."#
                .as_slice(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            auth_config: Some(dir.join("guard.json")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn call(method: &str, url: &str, body: Option<&Value>) -> (u16, Value) {
    let request = ureq::request(method, url).set("Authorization", "Bearer admin");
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

fn put_text(url: &str, text: &str) -> u16 {
    match ureq::put(url)
        .set("Authorization", "Bearer admin")
        .set("Content-Type", "text/turtle")
        .send_string(text)
    {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r.status(),
        Err(e) => panic!("{e}"),
    }
}

const SET: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://example.com/> .
ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; sh:name \"Station\" ;
  sh:property [ sh:path ex:name ; sh:minCount 1 ] , [ sh:path ex:code ] .
";

/// The rows of a query on the shapes' SPARQL, as `?var` → value (IRIs and literals bare).
fn select(base: &str, query: &str) -> Vec<serde_json::Map<String, Value>> {
    let prefixes = "PREFIX prov: <http://www.w3.org/ns/prov#>
PREFIX tts: <http://w3id.org/tripletrail/shapes#>
PREFIX sh: <http://www.w3.org/ns/shacl#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
";
    let r = ureq::get(&format!("{base}/$/datasets/kg/shapes/sparql"))
        .query("query", &format!("{prefixes}{query}"))
        .set("Authorization", "Bearer admin")
        .set("Accept", "application/sparql-results+json")
        .call()
        .unwrap();
    let answer: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    answer["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            b.as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v["value"].clone()))
                .collect()
        })
        .collect()
}

/// The activities, oldest first: their kind, agent, note and the version they made.
fn activities(base: &str) -> Vec<(String, String, String, String)> {
    select(
        base,
        "SELECT ?a ?kind ?by ?note ?made ?at WHERE { GRAPH <urn:tripletrail:shapes:history> {
           ?a a prov:Activity ; tts:changeKind ?kind ; prov:endedAtTime ?at .
           OPTIONAL { ?a prov:wasAssociatedWith ?by } OPTIONAL { ?a rdfs:comment ?note }
           OPTIONAL { ?a prov:generated ?made } OPTIONAL { ?a prov:invalidated ?made } } }
         ORDER BY ?at ?a",
    )
    .into_iter()
    .map(|r| {
        let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        (s("kind"), s("by"), s("note"), s("made"))
    })
    .collect()
}

/// The shape changes of the activity that made `made`, as `shape|of|path|change|field|old|new`.
fn changes(base: &str, made: &str) -> Vec<String> {
    let mut rows: Vec<String> = select(
        base,
        &format!(
            "SELECT * WHERE {{ GRAPH <urn:tripletrail:shapes:history> {{
               ?a prov:generated|prov:invalidated <{made}> . ?c prov:wasGeneratedBy ?a ;
               a tts:ShapeChange ; tts:change ?change .
               OPTIONAL {{ ?c tts:shape ?shape }} OPTIONAL {{ ?c tts:of ?of }}
               OPTIONAL {{ ?c tts:path ?path }} OPTIONAL {{ ?c tts:field ?field }}
               OPTIONAL {{ ?c tts:oldValue ?old }} OPTIONAL {{ ?c tts:newValue ?new }} }} }}"
        ),
    )
    .into_iter()
    .map(|r| {
        let s = |k: &str| {
            r.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .replace(EX, "ex:")
                .replace("http://www.w3.org/ns/shacl#", "sh:")
        };
        // A shape added or removed carries its Turtle: left out here.
        let (old, new) = if s("field").is_empty() {
            (String::new(), String::new())
        } else {
            (s("old"), s("new"))
        };
        [
            s("shape"),
            s("of"),
            s("path"),
            s("change"),
            s("field"),
            old,
            new,
        ]
        .join("|")
    })
    .collect();
    rows.sort();
    rows
}

#[test]
fn an_edit_records_who_when_the_note_and_the_old_and_new_values() {
    let dir = tripletrail_testdir::tempdir("shapes-history-edit");
    let base = start(&dir);
    let (status, answer) = call(
        "PUT",
        &format!("{base}/$/datasets/kg/shapes/files"),
        Some(&json!({ "files": { "shapes.ttl": SET } })),
    );
    assert_eq!(status, 200, "{answer}");
    // The first version: every shape added.
    let first = activities(&base);
    assert_eq!(
        first,
        [(
            "files".to_owned(),
            ADMIN.to_owned(),
            String::new(),
            "urn:tripletrail:shapes:version:1".to_owned()
        )]
    );
    let added = changes(&base, "urn:tripletrail:shapes:version:1");
    assert_eq!(added.len(), 3, "{added:#?}");
    assert_eq!(
        added,
        [
            "ex:StationShape|||added|||",
            "|ex:StationShape|<ex:code>|added|||",
            "|ex:StationShape|<ex:name>|added|||",
        ]
    );

    // An edit with a note: the code required, the name changed.
    let (status, answer) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit"),
        Some(&json!({ "note": "Codes are required", "changes": [
            { "shape": format!("{EX}StationShape"), "path": format!("{EX}code"),
              "constraint": "minCount", "value": 1 },
            { "shape": format!("{EX}StationShape"), "setting": "name", "value": "Stop" }
        ] })),
    );
    assert_eq!(status, 200, "{answer}");
    let all = activities(&base);
    assert_eq!(all.len(), 2, "{all:#?}");
    assert_eq!(
        all[1],
        (
            "edit".to_owned(),
            ADMIN.to_owned(),
            "Codes are required".to_owned(),
            "urn:tripletrail:shapes:version:2".to_owned()
        )
    );
    assert_eq!(
        changes(&base, "urn:tripletrail:shapes:version:2"),
        [
            "ex:StationShape|||changed|sh:name|Station|Stop",
            "|ex:StationShape|<ex:code>|changed|sh:minCount||1",
        ]
    );
    // The version it was made from.
    let used = select(
        &base,
        "SELECT ?v WHERE { GRAPH <urn:tripletrail:shapes:history> {
           ?a prov:generated <urn:tripletrail:shapes:version:2> ; prov:used ?v .
           <urn:tripletrail:shapes:version:2> prov:wasRevisionOf ?v } }",
    );
    assert_eq!(used.len(), 1);
    assert_eq!(used[0]["v"], "urn:tripletrail:shapes:version:1");
}

#[test]
fn files_rollback_and_packs_are_recorded_and_survive_a_restart() {
    let dir = tripletrail_testdir::tempdir("shapes-history-paths");
    let base = start(&dir);
    let file = format!("{base}/$/datasets/kg/shapes/files/shapes.ttl");
    assert_eq!(put_text(&file, SET), 200);
    // One file put: a property shape removed.
    let less = SET.replace(" , [ sh:path ex:code ]", "");
    assert_eq!(put_text(&file, &less), 200);
    assert_eq!(
        changes(&base, "urn:tripletrail:shapes:version:2"),
        ["|ex:StationShape|<ex:code>|removed|||"]
    );
    // A removed shape keeps its Turtle.
    let old = select(
        &base,
        "SELECT ?old WHERE { GRAPH <urn:tripletrail:shapes:history> {
           ?c tts:change \"removed\" ; tts:oldValue ?old } }",
    );
    assert!(
        old[0]["old"]
            .as_str()
            .unwrap()
            .contains("http://example.com/code"),
        "{old:?}"
    );
    // The same file again: an activity with no shape changes.
    assert_eq!(put_text(&file, &less), 200);
    assert!(changes(&base, "urn:tripletrail:shapes:version:3").is_empty());
    // A rollback to the first version says which it restored.
    let (status, answer) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/rollback?version=1"),
        None,
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        changes(&base, "urn:tripletrail:shapes:version:4"),
        ["|ex:StationShape|<ex:code>|added|||"]
    );
    let restored = select(
        &base,
        "SELECT ?v WHERE { GRAPH <urn:tripletrail:shapes:history> {
           ?a prov:generated <urn:tripletrail:shapes:version:4> ; tts:restored ?v } }",
    );
    assert_eq!(restored[0]["v"], "urn:tripletrail:shapes:version:1");

    // A pack installed, then removed.
    let pack = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://example.com/> .
ex:OperatorShape a sh:NodeShape ; sh:targetClass ex:Operator .
";
    let (status, answer) = call(
        "PUT",
        &format!("{base}/$/datasets/kg/shapes/pack"),
        Some(&json!({ "name": "rail", "version": "1.0", "files": { "pack.ttl": pack } })),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        changes(&base, "urn:tripletrail:shapes:pack:rail@1.0"),
        ["ex:OperatorShape|||added|||"]
    );
    let (status, answer) = call("DELETE", &format!("{base}/$/datasets/kg/shapes/pack"), None);
    assert_eq!(status, 200, "{answer}");

    let kinds = |base: &str| -> Vec<String> { activities(base).into_iter().map(|a| a.0).collect() };
    let expected = ["file", "file", "file", "rollback", "pack", "pack"];
    assert_eq!(kinds(&base), expected);
    assert!(activities(&base).iter().all(|a| a.1 == ADMIN));

    // Another server on the same folder reads the same history.
    let again = start(&dir);
    assert_eq!(kinds(&again), expected);
    assert_eq!(
        changes(&again, "urn:tripletrail:shapes:version:2"),
        ["|ex:StationShape|<ex:code>|removed|||"]
    );
}

#[test]
fn the_history_is_listed_newest_first_by_shape_and_in_pages() {
    let dir = tripletrail_testdir::tempdir("shapes-history-get");
    let base = start(&dir);
    let history = |query: &str| {
        let (status, answer) = call(
            "GET",
            &format!("{base}/$/datasets/kg/shapes/history{query}"),
            None,
        );
        assert_eq!(status, 200, "{answer}");
        answer
    };
    // No writes yet: no changes.
    assert_eq!(history(""), json!({ "changes": [], "more": false }));
    let file = format!("{base}/$/datasets/kg/shapes/files/shapes.ttl");
    assert_eq!(put_text(&file, SET), 200);
    let (status, answer) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit"),
        Some(&json!({ "note": "Codes are required", "changes": [
            { "shape": format!("{EX}StationShape"), "path": format!("{EX}code"),
              "constraint": "minCount", "value": 1 }
        ] })),
    );
    assert_eq!(status, 200, "{answer}");
    let other = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://example.com/> .
ex:OperatorShape a sh:NodeShape ; sh:targetClass ex:Operator .
";
    assert_eq!(
        put_text(
            &format!("{base}/$/datasets/kg/shapes/files/operator.ttl"),
            other
        ),
        200
    );

    let all = history("");
    assert_eq!(all["more"], false);
    let changes = all["changes"].as_array().unwrap();
    let seqs: Vec<u64> = changes.iter().map(|c| c["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, [3, 2, 1]);
    let edit = &changes[1];
    assert_eq!(edit["kind"], "edit");
    assert_eq!(edit["by"], ADMIN);
    assert_eq!(edit["note"], "Codes are required");
    assert_eq!(edit["version"], 2);
    assert_eq!(edit["from"], 1);
    assert!(edit["at"].as_str().unwrap().ends_with('Z'), "{edit}");
    assert_eq!(
        edit["shapes"],
        json!([{ "of": format!("{EX}StationShape"), "path": format!("<{EX}code>"),
                 "change": "changed",
                 "fields": [{ "field": "http://www.w3.org/ns/shacl#minCount",
                              "change": "changed", "new": "1" }] }])
    );
    // A shape added carries its Turtle.
    let added = &changes[0]["shapes"][0];
    assert_eq!(added["shape"], format!("{EX}OperatorShape"));
    assert_eq!(added["change"], "added");
    assert!(
        added["turtle"].as_str().unwrap().contains("Operator"),
        "{added}"
    );

    // shape=: the changes of one shape (its property shapes included), only those.
    let station = history(&format!(
        "?shape={}",
        urlencode(&format!("{EX}StationShape"))
    ));
    let seqs: Vec<u64> = station["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [2, 1]);
    assert!(
        station["changes"][1]["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["shape"] == format!("{EX}StationShape")
                || s["of"] == format!("{EX}StationShape")),
        "{station}"
    );

    // Pages: limit=, then before= the last one seen.
    let first = history("?limit=2");
    assert_eq!(first["more"], true);
    assert_eq!(first["changes"].as_array().unwrap().len(), 2);
    let next = history("?limit=2&before=2");
    assert_eq!(next["more"], false);
    assert_eq!(next["changes"][0]["seq"], 1);
    // limit is at most 500.
    let (status, _) = call(
        "GET",
        &format!("{base}/$/datasets/kg/shapes/history?limit=501"),
        None,
    );
    assert_eq!(status, 400);
    // Only for those who may read the shapes' files.
    let anonymous = ureq::get(&format!("{base}/$/datasets/kg/shapes/history")).call();
    assert!(
        matches!(anonymous, Err(ureq::Error::Status(401 | 403, _))),
        "{anonymous:?}"
    );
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

// A column added on the Records page (#1487) is a property shape of the class's node shape,
// written by the Shapes page's own edit: `search/classes` names the shape, the edit adds the
// property (to a refining shape of the own set, for a generated shape), and then the Records
// grid (`search/classes`), the Shapes page (`outline`) and its History all show the same.
#[test]
fn a_column_added_from_records_is_a_property_shape_on_the_shapes_page() {
    let dir = tripletrail_testdir::tempdir("shapes-history-records-column");
    let base = start(&dir);
    let classes = |base: &str| -> Vec<Value> {
        let (status, answer) = call("GET", &format!("{base}/kg/search/classes"), None);
        assert_eq!(status, 200, "{answer}");
        answer["classes"].as_array().unwrap().clone()
    };
    let class = |all: &[Value], id: &str| all.iter().find(|c| c["id"] == id).unwrap().clone();
    let before = class(&classes(&base), "Station");
    let shape = before["shape"]
        .as_str()
        .expect("the class names its node shape")
        .to_owned();
    assert!(shape.starts_with("urn:tripletrail:shape:"), "{before}");
    assert_eq!(before["writable"], true, "{before}");
    let platforms = format!("{EX}platforms");
    let (status, answer) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit"),
        Some(&json!({
            "properties": [{ "shape": shape, "path": platforms, "name": "Platforms",
                             "datatype": "http://www.w3.org/2001/XMLSchema#integer" }],
            "changes": [{ "shape": shape, "path": platforms, "constraint": "maxCount", "value": 1 }],
        })),
    );
    assert_eq!(status, 200, "{answer}");
    // The grid: the new column, writable, beside those the data gave.
    let after = class(&classes(&base), "Station");
    assert_eq!(after["shape"], shape.as_str(), "{after}");
    let props = after["properties"].as_array().unwrap();
    let column = props
        .iter()
        .find(|p| p["path"] == format!("<{platforms}>"))
        .unwrap_or_else(|| panic!("a platforms column in {after}"));
    assert_eq!(column["title"], "Platforms", "{column}");
    assert_eq!(column["kind"], "number", "{column}");
    assert_eq!(column["single"], true, "{column}");
    assert_eq!(column["writable"], true, "{column}");
    for key in ["code", "name"] {
        assert!(props.iter().any(|p| p["key"] == key), "{key} in {after}");
    }
    // The Shapes page: the same property on the same node shape, which the own set refines.
    let (status, outline) = call("GET", &format!("{base}/$/datasets/kg/shapes/outline"), None);
    assert_eq!(status, 200, "{outline}");
    let row = outline["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["iri"] == shape.as_str())
        .unwrap()
        .clone();
    assert!(
        row["properties"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["path"] == platforms.as_str()),
        "{row}"
    );
    // One change in the History, an edit.
    let kinds: Vec<String> = activities(&base).into_iter().map(|a| a.0).collect();
    assert_eq!(kinds, ["edit"]);
    // A link to another class is a reference column; a property the shape has is refused.
    let operator = format!("{EX}operator");
    let (status, answer) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit"),
        Some(
            &json!({ "properties": [{ "shape": shape, "path": operator, "class": format!("{EX}Operator") }] }),
        ),
    );
    assert_eq!(status, 200, "{answer}");
    let after = class(&classes(&base), "Station");
    let link = after["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == format!("<{operator}>"))
        .unwrap_or_else(|| panic!("an operator column in {after}"))
        .clone();
    assert_eq!(link["kind"], "reference", "{link}");
    assert_eq!(link["target"], "Operator", "{link}");
    let (status, _) = call(
        "POST",
        &format!("{base}/$/datasets/kg/shapes/edit"),
        Some(&json!({ "properties": [{ "shape": shape, "path": platforms }] })),
    );
    assert_eq!(status, 409);
}
