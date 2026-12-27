//! Refusing the writes that break a dataset's shapes (#1660): the setting `onViolation`, and
//! what SPARQL Update, RDF Patch and the Graph Store answer.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const TOKEN: &str = "s3cret";

/// A person has a name, and an email that nobody else has.
const SHAPES: &str = "@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
ex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ;
    sh:property [ sh:path ex:name ; sh:minCount 1 ; sh:message \"A person has a name\" ] ;
    sh:property [ sh:path ex:email ] ;
    sh:uniqueValuesFor ex:email .
";

const DATA: &str = "@prefix ex: <http://example.com/> .
ex:ann a ex:Person ; ex:name \"Ann\" ; ex:email \"ann@example.com\" .
GRAPH <urn:private> { ex:bob a ex:Person ; ex:name \"Bob\" ; ex:email \"bob@example.com\" . }
GRAPH <urn:open> { ex:eve a ex:Person ; ex:name \"Eve\" . }
";

fn serve(dir: &Path, data: &str, union: bool, auth: Option<PathBuf>) -> String {
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(union);
    engine.load(RdfFormat::TriG, data.as_bytes()).unwrap();
    let limited = auth.is_some();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            admin_token: (!limited).then(|| TOKEN.to_owned()),
            auth_config: auth,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn answer(r: Result<ureq::Response, ureq::Error>) -> (u16, String, String) {
    let r = match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let kind = r.content_type().to_owned();
    (r.status(), kind, r.into_string().unwrap())
}

fn admin(base: &str, method: &str, path: &str) -> ureq::Request {
    ureq::request(method, &format!("{base}/$/datasets/{path}"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
}

/// Gives `ds` its own shapes and sets it to `setting`; the answer.
fn set(base: &str, ds: &str, setting: &str) -> (u16, Value) {
    let (status, _, text) = answer(
        admin(base, "POST", &format!("{ds}/on-violation"))
            .query("onViolation", setting)
            .call(),
    );
    (status, serde_json::from_str(&text).unwrap_or(text.into()))
}

fn put_shapes(base: &str, ds: &str, shapes: &str) {
    let (status, _, text) =
        answer(admin(base, "PUT", &format!("{ds}/shapes/files/people.ttl")).send_string(shapes));
    assert!(status < 300, "{status} {text}");
}

fn post(base: &str, path: &str, kind: &str, accept: &str, body: &str) -> (u16, String, String) {
    answer(
        ureq::post(&format!("{base}/{path}"))
            .set("Content-Type", kind)
            .set("Accept", accept)
            .send_string(body),
    )
}

fn update(base: &str, ds: &str, text: &str) -> (u16, String) {
    let text = format!("PREFIX ex: <http://example.com/> {text}");
    let sent = post(
        base,
        &format!("{ds}/update"),
        "application/sparql-update",
        "*/*",
        &text,
    );
    (sent.0, sent.2)
}

/// Every quad of `ds`, sorted.
fn all(base: &str, ds: &str) -> Vec<String> {
    let (status, _, text) = answer(
        ureq::get(&format!("{base}/{ds}/data"))
            .set("Accept", "application/n-quads")
            .call(),
    );
    assert_eq!(status, 200, "{text}");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines.sort();
    lines
}

#[test]
fn a_write_that_adds_a_violation_is_refused_on_every_protocol() {
    let dir = tripletrail_testdir::tempdir("on-violation");
    let base = serve(&dir, DATA, false, None);
    put_shapes(&base, "kg", SHAPES);
    let shown = |base: &str| {
        let (_, _, text) = answer(admin(base, "GET", "kg").call());
        serde_json::from_str::<Value>(&text).unwrap()["onViolation"].clone()
    };
    assert_eq!(shown(&base), "flag");
    let nobody = "<http://example.com/cat> \
        <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://example.com/Person> .";
    // By default nothing is refused.
    assert_eq!(
        update(&base, "kg", "INSERT DATA { ex:cat a ex:Person }").0,
        200
    );
    assert_eq!(
        update(&base, "kg", "DELETE DATA { ex:cat a ex:Person }").0,
        200
    );

    assert_eq!(
        set(&base, "kg", "refuse"),
        (
            200,
            json!({ "dataset": "kg", "onViolation": "refuse", "slowShapes": [] })
        )
    );
    assert_eq!(shown(&base), "refuse");
    let before = all(&base, "kg");
    let request = |method: &str, path: &str, kind: &str, body: &str| {
        let r = ureq::request(method, &format!("{base}/kg/{path}")).set("Content-Type", kind);
        answer(if method == "DELETE" {
            r.call()
        } else {
            r.send_string(body)
        })
    };
    let insert = format!("INSERT DATA {{ {nobody} }}");
    let patch = format!("TX .\nA {nobody}\nTC .\n");
    for (method, path, kind, body) in [
        (
            "POST",
            "update",
            "application/sparql-update",
            insert.as_str(),
        ),
        ("POST", "patch", "application/rdf-patch", &patch),
        ("POST", "data?default", "text/turtle", nobody),
        ("PUT", "data?default", "text/turtle", nobody),
        ("POST", "data", "application/n-quads", nobody),
        ("PUT", "data", "application/n-quads", nobody),
    ] {
        let (status, kind, text) = request(method, path, kind, body);
        assert_eq!(status, 422, "{method} {path}: {text}");
        assert_eq!(kind, "application/problem+json", "{method} {path}");
        let problem: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(problem["resultCount"], 1, "{problem}");
        assert_eq!(problem["truncated"], false);
        let error = &problem["errors"][0];
        assert_eq!(error["focusNode"]["value"], "http://example.com/cat");
        assert_eq!(error["resultPath"], "<http://example.com/name>");
        assert_eq!(error["messages"], json!(["A person has a name"]));
        assert_eq!(all(&base, "kg"), before, "{method} {path}");
    }
    // Emptying a graph breaks no shape, nor does a write that brings what they ask for.
    let named = format!("{nobody} <http://example.com/cat> <http://example.com/name> \"Cat\" .");
    let (status, _, text) = request("POST", "data?default", "text/turtle", &named);
    assert_eq!(status, 204, "{text}");
    assert_eq!(request("DELETE", "data?default", "text/turtle", "").0, 204);

    // The report as RDF, for who asks for it.
    let (status, kind, text) = post(
        &base,
        "kg/update",
        "application/sparql-update",
        "text/turtle, application/json;q=0.5",
        &insert,
    );
    assert_eq!((status, kind.as_str()), (422, "text/turtle"), "{text}");
    for part in ["sh:ValidationReport", "sh:conforms", "example.com/cat>"] {
        assert!(text.contains(part), "{part}: {text}");
    }

    assert_eq!(set(&base, "kg", "flag").0, 200);
    assert_eq!(update(&base, "kg", &insert).0, 200);
}

/// The records' writes name the resource, the rule and the value of a refusal (#625).
#[test]
fn record_writes_say_why_they_are_refused() {
    let dir = tripletrail_testdir::tempdir("on-violation-records");
    let data = "@prefix ex: <http://example.com/> .
        ex:ann a ex:Person ; ex:name \"Ann\" ; ex:email \"ann@example.com\" ; ex:age 40 ; ex:boss ex:bob .
        ex:bob a ex:Person ; ex:name \"Bob\" ; ex:email \"bob@example.com\" ; ex:age 50 .
        ex:odd a ex:Person ; ex:age 200 .";
    let base = serve(&dir, data, false, None);
    let shapes = "@prefix ex: <http://example.com/> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        ex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ;
            sh:property [ sh:path ex:name ; sh:minCount 1 ;
                sh:message \"A person has a name\"@en, \"Een persoon heeft een naam\"@nl ] ;
            sh:property [ sh:path ex:age ; sh:maxInclusive 150 ] ;
            sh:property [ sh:path ex:email ; sh:pattern \"@example.com$\" ; sh:severity sh:Warning ] ;
            sh:property [ sh:path ex:boss ; sh:class ex:Person ; sh:message \"A boss is a person\" ] ;
            sh:uniqueValuesFor ex:email .";
    put_shapes(&base, "kg", shapes);
    let send = |method: &str, path: &str, body: &Value| {
        let (status, kind, text) = answer(
            ureq::request(method, &format!("{base}/kg/{path}"))
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
        );
        (
            status,
            kind,
            serde_json::from_str::<Value>(&text).unwrap_or(text.into()),
        )
    };
    let at = |name: &str| format!("api/v1/Person/http%3A%2F%2Fexample.com%2F{name}");
    let ann = at("ann");

    // By default a write is flagged; a dry run says nothing of a refusal.
    let (status, _, answered) = send("PATCH", &ann, &json!({ "age": 151 }));
    assert_eq!(status, 200, "{answered}");
    let (_, _, dry) = send("PATCH", &format!("{ann}?dry=true"), &json!({ "age": 152 }));
    assert_eq!(dry["violations"].as_array().unwrap().len(), 1, "{dry}");
    // Without an `sh:message`, in a sentence (#2244).
    let sentence = json!("age must be 150 or less.");
    assert_eq!(dry["violations"][0]["message"], sentence, "{dry}");
    assert_eq!(dry.get("refused"), None, "{dry}");
    assert_eq!(send("PATCH", &ann, &json!({ "age": 40 })).0, 200);

    assert_eq!(set(&base, "kg", "refuse").0, 200);
    let before = all(&base, "kg");
    let one = |answered: &Value| {
        let errors = answered["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{answered}");
        errors[0].clone()
    };
    // Create, replace, change.
    let (status, kind, refused) = send(
        "POST",
        "api/v1/Person",
        &json!({ "id": "http://example.com/cat", "age": 3 }),
    );
    assert_eq!((status, kind.as_str()), (422, "application/problem+json"));
    assert_eq!(refused["resultCount"], 1, "{refused}");
    let mut error = one(&refused);
    assert!(
        error["shape"]
            .take()
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert_eq!(
        error,
        json!({ "key": "name", "focusNode": "http://example.com/cat", "constraint": "sh:minCount",
                "name": "name", "message": "A person has a name", "shape": null })
    );
    let (status, _, refused) = send("PUT", &ann, &json!({ "age": 41 }));
    assert_eq!(
        (status, &one(&refused)["key"]),
        (422, &json!("name")),
        "{refused}"
    );
    let change = json!({ "age": 151 });
    let (status, _, refused) = send("PATCH", &ann, &change);
    assert_eq!(status, 422, "{refused}");
    let error = one(&refused);
    assert_eq!(
        (&error["key"], &error["value"], &error["constraint"]),
        (&json!("age"), &json!(151), &json!("sh:maxInclusive"))
    );
    assert_eq!(
        (&error["message"], &error["name"]),
        (&sentence, &json!("age"))
    );
    // In the reader's language.
    let dutch = ureq::request("PATCH", &format!("{base}/kg/{ann}"))
        .set("Accept-Language", "nl")
        .send_string(r#"{"name": null}"#);
    assert!(answer(dutch).2.contains("Een persoon heeft een naam"));
    // Deleting the boss of someone breaks the shape of the other record: no key of this one.
    let (status, _, refused) = send("DELETE", &at("bob"), &json!({}));
    assert_eq!(status, 422, "{refused}");
    let error = one(&refused);
    assert_eq!(error.get("key"), None, "{error}");
    assert_eq!(error["focusNode"], "http://example.com/ann");
    assert_eq!(error["value"], "http://example.com/bob");
    assert_eq!(error["resultPath"], "<http://example.com/boss>");
    // A dry run lists what is flagged as before, and says that the write would be refused.
    let (status, _, dry) = send("PATCH", &format!("{ann}?dry=true"), &change);
    assert_eq!((status, &dry["refused"]), (200, &json!(true)), "{dry}");
    assert_eq!(one(&dry)["key"], "age");
    assert_eq!(dry["violations"].as_array().unwrap().len(), 1, "{dry}");

    // A batch: the errors at the operation that adds them.
    let batch = json!({ "operations": [
        { "method": "PATCH", "dataset": "Person", "id": "http://example.com/ann", "record": { "age": 41 } },
        { "method": "POST", "dataset": "Person", "record": { "id": "http://example.com/cat", "name": "Cat", "email": "bob@example.com" } },
        { "method": "PATCH", "dataset": "Person", "id": "http://example.com/bob", "record": { "age": 151 } },
    ] });
    let (status, _, refused) = send("POST", "api/batch", &batch);
    assert_eq!(status, 422, "{refused}");
    assert_eq!(
        (&refused["written"], &refused["refused"]),
        (&json!(false), &json!(true))
    );
    let statuses: Vec<_> = refused["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["status"].as_u64().unwrap())
        .collect();
    assert_eq!(statuses, [424, 422, 422], "{refused}");
    assert_eq!(refused["results"][2]["errors"][0]["key"], "age");
    let (status, _, dry) = send("POST", "api/batch?dry=true", &batch);
    assert_eq!((status, &dry["refused"]), (200, &json!(true)), "{dry}");
    assert_eq!(dry["results"][0].get("refused"), None);
    assert_eq!(dry["results"][2]["refused"], true);
    // Rows of a CSV file.
    let csv = json!({ "dataset": "Person", "csv": "id,name,age\nhttp://example.com/c1,C,10\nhttp://example.com/c2,D,151\n" });
    let (status, _, report) = send("POST", "api/import", &csv);
    assert_eq!(
        (status, &report["written"]),
        (422, &json!(false)),
        "{report}"
    );
    assert_eq!(report["rejected"], 1, "{report}");
    assert_eq!(report["rows"][1]["errors"][0]["key"], "age", "{report}");
    let (status, _, report) = send("POST", "api/import?dry=true", &csv);
    assert_eq!(
        (status, &report["refused"]),
        (200, &json!(true)),
        "{report}"
    );
    assert_eq!(report["rows"][1]["refused"], true, "{report}");
    // GraphQL: an error of its own kind.
    let mutation = json!({ "query": "mutation { updatePerson(id: \"http://example.com/ann\", record: {age: 151}) { id } }" });
    let (status, _, answered) = send("POST", "graphql", &mutation);
    assert_eq!(status, 200, "{answered}");
    let error = &answered["errors"][0];
    assert_eq!(error["extensions"]["code"], "SHAPES_VIOLATED", "{answered}");
    assert_eq!(error["extensions"]["status"], 422);
    assert_eq!(error["extensions"]["violations"][0]["value"], 151);
    assert_eq!(all(&base, "kg"), before);

    // A warning never refuses, nor does what was wrong before.
    let (status, _, text) = send("PATCH", &ann, &json!({ "email": "ann@elsewhere.org" }));
    assert_eq!(status, 200, "{text}");
    let (status, _, text) = send("PATCH", &at("odd"), &json!({ "email": "odd@example.com" }));
    assert_eq!(status, 200, "{text}");
}

/// What the web UI shows (#1662): the message in the reader's language, JSON for the `Accept` of
/// a query editor, a refused lift, and how many violations there are.
#[test]
fn refusals_read_well_in_the_web_ui() {
    let dir = tripletrail_testdir::tempdir("on-violation-ui");
    let data = "@prefix ex: <http://example.com/> . ex:odd a ex:Person ; ex:email \"odd\" .";
    let base = serve(&dir, data, true, None);
    let shapes = "@prefix ex: <http://example.com/> . @prefix sh: <http://www.w3.org/ns/shacl#> .
        ex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ;
            sh:property [ sh:path ex:name ; sh:minCount 1 ;
                sh:message \"A person has a name\"@en, \"Een persoon heeft een naam\"@nl ] ;
            sh:property [ sh:path ex:email ; sh:pattern \"@\" ; sh:severity sh:Warning ] .";
    put_shapes(&base, "kg", shapes);
    let post = |path: &str, kind: &str, accept: &str, body: &str| {
        answer(
            ureq::post(&format!("{base}/{path}"))
                .set("Authorization", &format!("Bearer {TOKEN}"))
                .set("Content-Type", kind)
                .set("Accept", accept)
                .set("Accept-Language", "nl-BE,nl;q=0.9,en;q=0.8")
                .send_string(body),
        )
    };
    // The warning is a result, but no violation.
    let (status, _, text) = post(
        "$/datasets/kg/shapes/edit?dry=true&validate=true",
        "application/json",
        "application/json",
        "{}",
    );
    assert_eq!(status, 200, "{text}");
    let found = &serde_json::from_str::<Value>(&text).unwrap()["validation"];
    assert_eq!(
        (&found["after"], &found["violations"]),
        (&json!(2), &json!(1))
    );

    assert_eq!(set(&base, "kg", "refuse").0, 200);
    let before = all(&base, "kg");
    let refused = |(status, kind, text): (u16, String, String)| {
        assert_eq!(status, 422, "{text}");
        assert_eq!(kind, "application/problem+json", "{text}");
        let refused: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            refused["errors"][0]["message"],
            "Een persoon heeft een naam"
        );
        assert_eq!(all(&base, "kg"), before);
    };
    refused(post(
        "kg/update",
        "application/sparql-update",
        "text/plain,*/*;q=0.9",
        "INSERT DATA { <http://example.com/new> a <http://example.com/Person> }",
    ));
    let (status, _, text) = post("kg/import?name=p.csv", "text/csv", "*/*", "id\n1\n");
    assert!(status < 300, "{text}");
    let upload: Value = serde_json::from_str(&text).unwrap();
    let id = upload["id"].as_str().unwrap();
    refused(post(
        &format!("kg/import/{id}/run?graph=http://example.com/g"),
        "application/sparql-query",
        "*/*",
        "CONSTRUCT { <http://example.com/new> a <http://example.com/Person> } WHERE {}",
    ));
}

/// A blank node embedded in a record has the key it is at, and a feature of the OGC API is
/// refused as its record is (#625).
#[test]
fn embedded_objects_and_features_are_refused_by_key() {
    let dir = tripletrail_testdir::tempdir("on-violation-embedded");
    let mut data = "@prefix ex: <http://example.com/> . @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n".to_owned();
    for i in 0..4 {
        data.push_str(&format!(
            "ex:s{i} a ex:Station ; ex:tracks {i} ; ex:address [ a ex:Address ; ex:city \"C{i}\" ] ;\n\
               geo:hasGeometry [ geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral ] .\n"
        ));
    }
    let base = serve(&dir, &data, false, None);
    put_shapes(
        &base,
        "kg",
        "@prefix ex: <http://example.com/> . @prefix sh: <http://www.w3.org/ns/shacl#> .
         ex:AddressShape a sh:NodeShape ; sh:targetClass ex:Address ;
             sh:property [ sh:path ex:city ; sh:minLength 2 ] .
         ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ;
             sh:property [ sh:path ex:tracks ; sh:maxInclusive 30 ] .",
    );
    assert_eq!(set(&base, "kg", "refuse").0, 200);
    let before = all(&base, "kg");
    let id = "http%3A%2F%2Fexample.com%2Fs1";
    for (path, body, key) in [
        (
            format!("api/v1/Station/{id}"),
            json!({ "address": { "type": "http://example.com/Address", "city": "X" } }),
            "address.city",
        ),
        (
            format!("ogc/collections/Station/items/{id}"),
            json!({ "type": "Feature", "properties": { "tracks": 31 } }),
            "tracks",
        ),
    ] {
        let (status, kind, text) = answer(
            ureq::request("PATCH", &format!("{base}/kg/{path}"))
                .set("Content-Type", "application/merge-patch+json")
                .send_string(&body.to_string()),
        );
        assert_eq!(status, 422, "{path}: {text}");
        assert_eq!(kind, "application/problem+json", "{path}");
        let refused: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(refused["resultCount"], 1, "{refused}");
        assert_eq!(refused["errors"][0]["key"], key, "{refused}");
        assert_eq!(all(&base, "kg"), before);
    }
}

/// A workspace works on a copy that refuses nothing; what it sends back to the dataset, its
/// changes as a patch, is refused like any other write (#1661).
#[test]
fn the_changes_of_a_workspace_are_refused_when_they_add_a_violation() {
    let dir = tripletrail_testdir::tempdir("on-violation-workspace");
    let base = serve(&dir, DATA, false, None);
    put_shapes(&base, "kg", SHAPES);
    assert_eq!(set(&base, "kg", "refuse").0, 200);
    let before = all(&base, "kg");
    let own = |method: &str, path: &str, kind: &str, body: &str| {
        let (status, _, text) = answer(
            ureq::request(method, &format!("{base}/$/workspaces{path}"))
                .set("Authorization", &format!("Bearer {TOKEN}"))
                .set("Content-Type", kind)
                .send_string(body),
        );
        assert!(status < 300, "{status} {text}");
        text
    };
    let made: Value = serde_json::from_str(&own(
        "POST",
        "",
        "application/json",
        r#"{"files": {"README.md": "x"}}"#,
    ))
    .unwrap();
    let id = made["id"].as_str().unwrap();
    let overlay = format!("/{id}/overlay");
    own("POST", &overlay, "application/json", r#"{"dataset": "kg"}"#);
    own(
        "POST",
        &format!("/{id}/update"),
        "application/sparql-update",
        "INSERT DATA { <http://example.com/x> a <http://example.com/Person> }",
    );
    let (_, _, patch) = answer(
        ureq::get(&format!("{base}/$/workspaces{overlay}/patch"))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .call(),
    );
    assert!(patch.contains("A <http://example.com/x>"), "{patch}");
    let (status, _, body) = post(&base, "kg/patch", "application/rdf-patch", "*/*", &patch);
    assert_eq!(status, 422, "{body}");
    assert!(body.contains("A person has a name"), "{body}");
    assert_eq!(all(&base, "kg"), before);
}

/// RDF4J's client raises its `ValidationException` for a `409` with a report of the type that
/// RDF4J's own SHACL store sends (#1661).
#[test]
fn rdf4j_gets_the_report_that_its_client_reads() {
    let dir = tripletrail_testdir::tempdir("on-violation-rdf4j");
    let base = serve(&dir, DATA, false, None);
    put_shapes(&base, "kg", SHAPES);
    let repo = format!("{base}/rdf4j-server/repositories/kg");
    let send = |method: &str, url: &str, kind: &str, body: &str| {
        let r = ureq::request(method, url)
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .set("Content-Type", kind)
            .send_string(body);
        let full = match &r {
            Ok(r) | Err(ureq::Error::Status(_, r)) => {
                r.header("Content-Type").unwrap_or_default().to_owned()
            }
            Err(e) => panic!("{e}"),
        };
        let (status, _, body) = answer(r);
        (status, full, body)
    };
    let nameless = "<http://example.com/caf\u{e9}> a <http://example.com/Person> .";
    let statements = format!("{repo}/statements");
    // With the setting off nothing changes.
    let (status, _, body) = send("POST", &statements, "text/turtle", nameless);
    assert_eq!(status, 204, "{body}");
    let gone = "DELETE DATA { <http://example.com/caf\u{e9}> a <http://example.com/Person> }";
    assert_eq!(
        send("POST", &statements, "application/sparql-update", gone).0,
        204
    );
    assert_eq!(set(&base, "kg", "refuse").0, 200);
    let before = all(&base, "kg");

    let refused = |(status, kind, body): (u16, String, String)| {
        assert_eq!(status, 409, "{body}");
        assert_eq!(
            kind,
            "application/shacl-validation-report+n-quads; charset=utf-8"
        );
        let report: Vec<_> = tripletrail::oxigraph::io::RdfParser::from_format(RdfFormat::NQuads)
            .for_slice(body.as_bytes())
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            report
                .iter()
                .any(|q| q.predicate.as_str().ends_with("#conforms")
                    && q.object.to_string().starts_with("\"false\"")),
            "{body}"
        );
        assert!(
            report
                .iter()
                .any(|q| q.predicate.as_str().ends_with("#resultMessage")
                    && q.object.to_string() == "\"A person has a name\""),
            "{body}"
        );
        assert_eq!(all(&base, "kg"), before);
        body
    };
    let body = refused(send("POST", &statements, "text/turtle", nameless));
    assert!(
        body.contains("focusNode> <http://example.com/caf\u{e9}>"),
        "{body}"
    );
    refused(send("PUT", &statements, "text/turtle", nameless));
    let update = "DELETE WHERE { ?s <http://example.com/name> \"Ann\" }";
    refused(send(
        "POST",
        &statements,
        "application/sparql-update",
        update,
    ));
    let pattern = "?pred=%3Chttp%3A%2F%2Fexample.com%2Fname%3E&context=null";
    refused(send(
        "DELETE",
        &format!("{statements}{pattern}"),
        "text/plain",
        "",
    ));

    // A transaction is refused at its commit, stays open, and can be rolled back or repaired.
    let begin = || {
        let r = ureq::post(&format!("{repo}/transactions"))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .call()
            .unwrap();
        assert_eq!(r.status(), 201);
        r.header("Location").unwrap().to_owned()
    };
    let act = |t: &str, action: &str, body: &str| {
        send("PUT", &format!("{t}?action={action}"), "text/turtle", body)
    };
    let t = begin();
    assert_eq!(act(&t, "ADD", nameless).0, 200);
    refused(act(&t, "COMMIT", ""));
    assert_eq!(send("DELETE", &t, "text/plain", "").0, 204);
    assert_eq!(act(&t, "COMMIT", "").0, 404);
    assert_eq!(all(&base, "kg"), before);
    let t = begin();
    assert_eq!(act(&t, "ADD", nameless).0, 200);
    refused(act(&t, "COMMIT", ""));
    let name = "<http://example.com/caf\u{e9}> <http://example.com/name> \"Caf\u{e9}\" .";
    assert_eq!(act(&t, "ADD", name).0, 200);
    assert_eq!(act(&t, "COMMIT", "").0, 200);
    assert_eq!(all(&base, "kg").len(), before.len() + 2);
}

/// A load past the limit changes nothing, also where a PUT would have emptied the graph.
#[test]
fn a_load_that_is_too_large_to_check_is_a_413() {
    let dir = tripletrail_testdir::tempdir("on-violation-large");
    let base = serve(&dir, DATA, false, None);
    put_shapes(&base, "kg", SHAPES);
    set(&base, "kg", "refuse");
    let before = all(&base, "kg");
    let body: String = (0..100_001)
        .map(|i| format!("<urn:s{i}> <urn:p> {i} .\n"))
        .collect();
    for method in ["PUT", "POST"] {
        let (status, _, text) = answer(
            ureq::request(method, &format!("{base}/kg/data?default"))
                .set("Content-Type", "text/turtle")
                .send_string(&body),
        );
        assert_eq!(status, 413, "{text}");
        assert!(text.contains("onViolation=flag"), "{text}");
        assert_eq!(all(&base, "kg"), before);
    }
}

#[test]
fn the_setting_lasts_and_goes_with_the_shapes() {
    let dir = tripletrail_testdir::tempdir("on-violation-kept");
    let base = serve(&dir, DATA, false, None);
    put_shapes(&base, "kg", SHAPES);
    // Asked for what it does not know, it changes nothing.
    assert_eq!(set(&base, "kg", "maybe").0, 400);
    assert_eq!(
        answer(admin(&base, "POST", "kg/on-violation").call()).0,
        400
    );
    assert_eq!(set(&base, "kg", "refuse").0, 200);
    let bad = "INSERT DATA { ex:cat a ex:Person }";

    // A server that serves the dataset again refuses from its first write.
    let again = serve(&dir, DATA, false, None);
    assert_eq!(update(&again, "kg", bad).0, 422);
    // New shapes hold for the next write.
    put_shapes(
        &again,
        "kg",
        &SHAPES.replace("sh:minCount 1", "sh:minCount 0"),
    );
    assert_eq!(update(&again, "kg", bad).0, 200);
    put_shapes(&again, "kg", SHAPES);
    assert_eq!(
        update(&again, "kg", "INSERT DATA { ex:dan a ex:Person }").0,
        422
    );

    // After a swap the new dataset has the shapes of the old, and the setting.
    let new = |query: &[(&str, &str)]| {
        let mut r = ureq::post(&format!("{again}/$/datasets"))
            .set("Authorization", &format!("Bearer {TOKEN}"));
        for (k, v) in query {
            r = r.query(k, v);
        }
        answer(r.call())
    };
    assert_eq!(new(&[("name", "next"), ("type", "mem")]).0, 200);
    let live = new(&[("name", "live"), ("alias-of", "kg")]);
    assert_eq!(live.0, 200, "{}", live.2);
    assert_eq!(update(&again, "next", bad).0, 200);
    let swapped = answer(
        admin(&again, "POST", "live/swap")
            .query("to", "next")
            .call(),
    );
    assert_eq!(swapped.0, 200, "{}", swapped.2);
    assert_eq!(
        update(&again, "live", "INSERT DATA { ex:dan a ex:Person }").0,
        422
    );
}

#[test]
fn shapes_that_cannot_be_checked_are_a_409_and_slow_ones_are_named() {
    let dir = tripletrail_testdir::tempdir("on-violation-shapes");
    let model = |shapes: &str| {
        format!(
            "@prefix ex: <http://example.com/> . @prefix sh: <http://www.w3.org/ns/shacl#> .
             GRAPH <urn:model> {{ {shapes} }}"
        )
    };
    let base = serve(
        &dir,
        &model(
            "ex:S a sh:NodeShape ; sh:targetClass ex:Person ; sh:property [ sh:path ex:name ; sh:minCount \"many\" ] .",
        ),
        false,
        None,
    );
    let (status, text) = set(&base, "kg", "refuse");
    assert_eq!(status, 409, "{text}");
    assert!(
        text.as_str().unwrap().contains("can't be checked"),
        "{text}"
    );
    // Nothing changed.
    assert_eq!(
        update(&base, "kg", "INSERT DATA { ex:cat a ex:Person }").0,
        200
    );

    let dir = tripletrail_testdir::tempdir("on-violation-slow");
    let base = serve(
        &dir,
        &model(
            "ex:Query a sh:NodeShape ; sh:targetClass ex:Person ;
                sh:sparql [ sh:select \"SELECT $this WHERE { $this <urn:p> 1 }\" ] .",
        ),
        false,
        None,
    );
    let (_, answer) = set(&base, "kg", "refuse");
    assert_eq!(
        answer["slowShapes"],
        json!([{ "shape": "http://example.com/Query", "reason": "sparql" }])
    );
    // A write that leaves the shapes in the data broken is refused with the reason.
    let (status, text) = update(
        &base,
        "kg",
        "INSERT DATA { GRAPH <urn:model> { ex:Query <http://www.w3.org/ns/shacl#property> \
         [ <http://www.w3.org/ns/shacl#path> ex:p ; <http://www.w3.org/ns/shacl#minCount> \"x\" ] } }",
    );
    assert_eq!(status, 422, "{text}");
    assert!(
        text.contains("shapes that writes can't be checked with"),
        "{text}"
    );
}

/// The check reads all the data; the answer names only what the caller wrote or may read.
#[test]
fn a_caller_who_reads_some_graphs_learns_nothing_of_the_others() {
    use tripletrail_server::auth::{sha256, to_hex};
    let dir = tripletrail_testdir::tempdir("on-violation-grants");
    std::fs::write(
        dir.join("kg.ttl"),
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> . @prefix ex: <http://example.org/> .
         ex:S a sg:Policy ; sg:group \"some\" ; sg:readGraph <urn:open> ; sg:writeGraph <urn:open> .
         ex:A a sg:Policy ; sg:group \"adders\" ; sg:readAllGraphs true ; sg:appendAllGraphs true .
         ex:B a sg:Policy ; sg:group \"blind\" ; sg:appendAllGraphs true .",
    )
    .unwrap();
    let keys: Vec<Value> = ["some", "adders", "blind", "tripletrail:admin"]
        .iter()
        .map(|g| {
            let hash = to_hex(&sha256(g.as_bytes()));
            json!({"sha256": hash, "agent": format!("https://example.org/{g}"), "groups": [g]})
        })
        .collect();
    let guard = json!({"auth": {"apiKeys": keys}, "datasets": {"kg": {"policies": ["kg.ttl"]}}});
    std::fs::write(dir.join("guard.json"), guard.to_string()).unwrap();
    let base = serve(&dir, DATA, true, Some(dir.join("guard.json")));
    let call = |key: &str, method: &str, path: &str| {
        ureq::request(method, &format!("{base}/{path}"))
            .set("Authorization", &format!("Bearer {key}"))
    };
    let root = "tripletrail:admin";
    let put = call(root, "PUT", "$/datasets/kg/shapes/files/people.ttl").send_string(SHAPES);
    assert!(answer(put).0 < 300);
    let refuse = "$/datasets/kg/on-violation?onViolation=refuse";
    for key in ["some", "adders", "blind"] {
        assert_eq!(answer(call(key, "POST", refuse).call()).0, 403, "{key}");
    }
    assert_eq!(answer(call(root, "POST", refuse).call()).0, 200);

    // An email that someone has whom only some callers may read.
    let taken = "<http://example.com/eve> <http://example.com/email> \"bob@example.com\"";
    for (key, sees_bob) in [("some", false), ("blind", false), ("adders", true)] {
        for accept in ["*/*", "application/n-triples"] {
            let gsp = call(key, "POST", "kg/data?graph=urn:open")
                .set("Content-Type", "text/turtle")
                .set("Accept", accept)
                .send_string(&format!("{taken} ."));
            let sparql = call(key, "POST", "kg/update")
                .set("Content-Type", "application/sparql-update")
                .set("Accept", accept)
                .send_string(&format!("INSERT DATA {{ GRAPH <urn:open> {{ {taken} }} }}"));
            let mut ways = vec![("graph store", gsp), ("update", sparql)];
            // Who reads nothing finds no record to change.
            if key != "blind" {
                let eve = "kg/api/v1/Person/http%3A%2F%2Fexample.com%2Feve";
                let record = call(key, "PATCH", eve)
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"email": "bob@example.com"}"#);
                ways.push(("record", record));
            }
            for (way, r) in ways {
                let (status, _, text) = answer(r);
                assert_eq!(status, 422, "{key} {way}: {text}");
                assert!(text.contains("example.com/eve"), "{key} {way}: {text}");
                assert_eq!(
                    text.contains("example.com/bob"),
                    sees_bob,
                    "{key} {way}: {text}"
                );
            }
        }
    }
    // Reading and adding together, the grants of an application that logs: what breaks no
    // shape is added.
    let added = call("adders", "POST", "kg/data?graph=urn:open")
        .set("Content-Type", "text/turtle")
        .send_string("<http://example.com/eve> <http://example.com/email> \"eve@example.com\" .");
    assert_eq!(answer(added).0, 204);
}
