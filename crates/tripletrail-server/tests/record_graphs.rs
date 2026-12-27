//! #2417: where a new record of a class goes on a union default graph: the graphs that
//! `/search/graphs` lists and proposes, and a CSV import into one of them.

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::auth::{sha256, to_hex};
use tripletrail_server::{Options, Server};

const DATA: &str = "@prefix ex: <http://example.com/> .
    <urn:work> { ex:w1 a ex:WorkOrder ; ex:number 1 . ex:w2 a ex:WorkOrder ; ex:number 2 . }
    <urn:insp> { ex:i1 a ex:Inspection ; ex:number 1 . }
    <urn:assets> { ex:p1 a ex:Pipe ; ex:number 1 . ex:v1 a ex:Valve ; ex:number 1 . }
    <urn:old> { ex:v2 a ex:Valve ; ex:number 2 . }
    { ex:n1 a ex:Note ; ex:number 1 . }";

/// A server on [`DATA`]: `steward` writes every graph, `field` reads the assets and writes the
/// work orders, `logger` only adds inspections, `reader` writes nothing.
fn serve(trig: &str, union: bool) -> String {
    let dir = tripletrail_testdir::tempdir("record-graphs");
    std::fs::write(
        dir.join("water.ttl"),
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> . @prefix ex: <https://example.org/policy/> .
         ex:S a sg:Policy ; sg:group \"steward\" ; sg:writeAllGraphs true .
         ex:F a sg:Policy ; sg:group \"field\" ; sg:readGraph <urn:assets> ; sg:writeGraph <urn:work> .
         ex:L a sg:Policy ; sg:group \"logger\" ; sg:readAllGraphs true ; sg:appendGraph <urn:insp> .
         ex:R a sg:Policy ; sg:group \"reader\" ; sg:readAllGraphs true .",
    )
    .unwrap();
    let keys: Vec<Value> = ["steward", "field", "logger", "reader"]
        .iter()
        .map(|k| {
            let sha = to_hex(&sha256(k.as_bytes()));
            json!({ "sha256": sha, "agent": format!("https://example.org/people/{k}"), "groups": [k] })
        })
        .collect();
    let guard = json!({
        "auth": { "apiKeys": keys },
        "datasets": { "water": { "policies": ["water.ttl"] } },
    });
    std::fs::write(dir.join("guard.json"), guard.to_string()).unwrap();
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(union);
    engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    let options = Options {
        threads: 2,
        auth_config: Some(dir.join("guard.json")),
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", [("water".to_owned(), engine)], options).unwrap();
    let base = format!("http://{}/water", server.address());
    server.spawn();
    base
}

fn call(method: &str, url: &str, key: &str, body: Option<Value>) -> (u16, Value) {
    let request = ureq::request(method, url).set("X-API-Key", key);
    let answer = match body {
        None => request.call(),
        Some(b) => request
            .set("Content-Type", "application/json")
            .send_string(&b.to_string()),
    };
    let (code, text) = match answer {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    };
    (code, serde_json::from_str(&text).unwrap_or(json!(text)))
}

fn graphs(base: &str, key: &str, class: &str) -> Value {
    let (code, body) = call(
        "GET",
        &format!("{base}/search/graphs?class={class}"),
        key,
        None,
    );
    assert_eq!(code, 200, "{body}");
    body
}

#[test]
fn the_graph_of_the_class_is_proposed() {
    let base = serve(DATA, true);
    let all = json!(["default", "urn:assets", "urn:insp", "urn:old", "urn:work"]);
    for (class, proposed) in [
        ("WorkOrder", "urn:work"),
        ("Inspection", "urn:insp"),
        // In two graphs, and in the default graph.
        ("Valve", "default"),
        ("Note", "default"),
    ] {
        assert_eq!(
            graphs(&base, "steward", class),
            json!({ "graphs": all, "proposed": proposed }),
            "{class}"
        );
    }
    // Also where the class is somewhere else: the one graph the caller may add to.
    for (key, class, graph) in [
        ("field", "WorkOrder", "urn:work"),
        ("field", "Pipe", "urn:work"),
        ("logger", "Inspection", "urn:insp"),
        ("logger", "Note", "urn:insp"),
    ] {
        assert_eq!(
            graphs(&base, key, class),
            json!({ "graphs": [graph], "proposed": graph }),
            "{key} {class}"
        );
    }
    assert_eq!(graphs(&base, "reader", "Note"), json!({ "graphs": [] }));
    let (code, _) = call(
        "GET",
        &format!("{base}/search/graphs?class=No"),
        "steward",
        None,
    );
    assert_eq!(code, 404);
    let (code, _) = call("GET", &format!("{base}/search/graphs"), "steward", None);
    assert_eq!(code, 400);
}

#[test]
fn nothing_to_choose_without_a_union_or_named_graphs() {
    let only = "@prefix ex: <http://example.com/> . { ex:n1 a ex:Note ; ex:number 1 . }";
    for (data, union) in [(DATA, false), (only, true)] {
        let base = serve(data, union);
        assert_eq!(graphs(&base, "steward", "Note"), json!({ "graphs": [] }));
    }
}

#[test]
fn an_import_writes_its_new_records_to_the_graph() {
    let base = serve(DATA, true);
    let import = |key: &str, query: &str, graph: Option<&str>| {
        let mut body = json!({
            "dataset": "WorkOrder",
            "csv": "id,number\nhttp://example.com/w1,10\nhttp://example.com/w3,3\n",
        });
        if let Some(g) = graph {
            body["graph"] = g.into();
        }
        call(
            "POST",
            &format!("{base}/api/import{query}"),
            key,
            Some(body),
        )
    };
    // Without the graph the new record is for the default graph, which `field` may not write.
    let (code, body) = import("field", "?dry=true", None);
    assert_eq!(code, 403, "{body}");
    assert!(
        body.to_string()
            .contains("You may not write to the default graph"),
        "{body}"
    );
    let (code, body) = import("field", "", Some("urn:assets"));
    assert_eq!(code, 403, "{body}");
    assert!(
        body.to_string()
            .contains("You may not write to the graph <urn:assets>"),
        "{body}"
    );
    let (code, body) = import("field", "", Some("urn:work"));
    assert_eq!(
        (code, &body["created"], &body["updated"]),
        (200, &json!(1), &json!(1)),
        "{body}"
    );
    let (_, held) = call(
        "GET",
        &format!(
            "{base}/query?query=SELECT%20%3Fs%20%3Fn%20WHERE%20%7BGRAPH%20%3Curn%3Awork%3E%20%7B%3Fs%20%3Chttp%3A%2F%2Fexample.com%2Fnumber%3E%20%3Fn%7D%7D"
        ),
        "field",
        None,
    );
    assert_eq!(
        held["results"]["bindings"].as_array().map(Vec::len),
        Some(3),
        "{held}"
    );
    let (code, body) = call(
        "POST",
        &format!("{base}/api/import"),
        "steward",
        Some(json!({ "dataset": "WorkOrder", "csv": "number\n1\n", "graph": 3 })),
    );
    assert_eq!(code, 400, "{body}");
}
