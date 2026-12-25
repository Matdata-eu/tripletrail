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
            for (way, r) in [("graph store", gsp), ("update", sparql)] {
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
