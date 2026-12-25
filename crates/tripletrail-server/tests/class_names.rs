//! A class and its properties have one name in the addresses of the APIs, with and without a shape
//! of the dataset's own (#2008) and a kept entailment (#2057).

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// `ex:WorkOrder` and another vocabulary's `WorkOrder`.
const DATA: &str = r#"@prefix ex: <http://example.com/a/> .
@prefix other: <http://example.com/b/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:w1 a ex:WorkOrder ; ex:status "open" ; geo:hasGeometry [ geo:asWKT "POINT(4 50)"^^geo:wktLiteral ] .
ex:w2 a other:WorkOrder ; other:cost 3 ; geo:hasGeometry [ geo:asWKT "POINT(5 50)"^^geo:wktLiteral ] .
ex:s1 a ex:Site ; ex:status "x" .
"#;

fn call(method: &str, url: &str, body: Option<(&str, &str)>) -> (u16, Value) {
    let request = ureq::request(method, url).set("Authorization", "Bearer t");
    let answer = match body {
        Some((kind, text)) => request.set("Content-Type", kind).send_string(text),
        None => request.call(),
    };
    let answer = match answer {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{url}: {e}"),
    };
    let status = answer.status();
    let text = answer.into_string().unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// The name and the class of each entry of the list at `url`.
fn names(url: &str, list: &str) -> Vec<(String, String)> {
    let (status, page) = call("GET", url, None);
    assert_eq!(status, 200, "{url}: {page}");
    let mut out: Vec<_> = page[list]
        .as_array()
        .unwrap_or_else(|| panic!("{url}: {page}"))
        .iter()
        .map(|c| {
            (
                c["id"].as_str().unwrap().to_owned(),
                c["class"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn a_class_keeps_its_name_when_it_gets_a_shape() {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let dir = tripletrail_testdir::tempdir("class-names");
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("ds".to_owned(), engine)],
        Options {
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let root = format!("http://{}", server.address());
    let base = format!("{root}/ds");
    server.spawn();
    let lists = || {
        [
            names(&format!("{base}/api/v1"), "datasets"),
            names(&format!("{base}/search/classes"), "classes"),
            names(&format!("{base}/ogc/collections"), "collections"),
        ]
    };
    let generated = lists();
    assert_eq!(generated[0].len(), 3, "{generated:?}");
    assert!(generated[0].iter().any(|(id, _)| id == "WorkOrder_2"));

    // An own shape for the one class, then for the other, then for both.
    let shape = |prefix: &str| {
        format!(
            "<urn:{prefix}> a sh:NodeShape ; sh:targetClass {prefix}:WorkOrder ;\n\
               tts:iriTemplate \"http://example.com/id/{{uuid}}\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property [ sh:path ex:status ; sh:maxCount 1 ] .\n"
        )
    };
    for own in [vec!["ex"], vec!["other"], vec!["ex", "other"]] {
        let shapes: String = own.iter().map(|p| shape(p)).collect();
        let (status, answer) = call(
            "PUT",
            &format!("{root}/$/datasets/ds/shapes/files/own.ttl"),
            Some((
                "text/turtle",
                &format!(
                    "@prefix ex: <http://example.com/a/> .\n\
                     @prefix other: <http://example.com/b/> .\n\
                     @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                     @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                     @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n{shapes}"
                ),
            )),
        );
        assert!(status < 300, "{answer}");
        assert_eq!(lists(), generated, "{own:?}");
    }

    // The name of before 1.0 still answers, and nothing gives it.
    for name in ["WorkOrder", "work-order"] {
        let (status, page) = call("GET", &format!("{base}/api/v1/{name}"), None);
        assert_eq!(status, 200, "{name}: {page}");
        assert_eq!(page["@graph"].as_array().unwrap().len(), 1, "{page}");
        let (status, answer) = call(
            "POST",
            &format!("{base}/api/batch?dry=true"),
            Some((
                "application/json",
                &json!({ "operations": [{ "method": "POST", "dataset": name, "record": { "id": "http://example.com/id/new" } }] })
                    .to_string(),
            )),
        );
        assert_eq!(status, 200, "{name}: {answer}");
        let (status, answer) = call(
            "GET",
            &format!("{base}/search/labels?q=w&class={name}"),
            None,
        );
        assert_eq!(status, 200, "{name}: {answer}");
    }
    let (_, definition) = call("GET", &format!("{base}/api/openapi.json"), None);
    let paths = definition["paths"].as_object().unwrap();
    assert!(paths.contains_key("/v1/WorkOrder"), "{:?}", paths.keys());
    assert!(!definition.to_string().contains("work-order"));
}

/// The properties of the data keep their keys and names under a kept entailment, whatever the
/// IRIs of the super-properties it adds (#2057).
#[test]
fn inferred_properties_take_no_keys() {
    const DATA: &str = "@prefix ex: <https://example.org/def/> .\n\
        @prefix dct: <http://purl.org/dc/terms/> .\n\
        @prefix up: <http://a.example.org/up/> .\n\
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
        ex:description rdfs:subPropertyOf dct:description . ex:creator rdfs:subPropertyOf dct:creator .\n\
        ex:creator rdfs:subPropertyOf up:creator .\n\
        <http://example.org/anna> a ex:Person ; ex:name \"Anna\" .\n\
        <http://example.org/p1> a ex:Painting ; ex:description \"Oil on canvas\" ; ex:creator <http://example.org/anna> .\n";
    // The key, the title and the path of each property of a painting.
    let properties = |entailed: bool| -> Vec<[String; 3]> {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
        if entailed {
            engine
                .set_rdfs_entailment(Some(
                    tripletrail::oxigraph::model::NamedNode::new("urn:tripletrail:inferred")
                        .unwrap(),
                ))
                .unwrap();
            engine.set_union_default_graph(true);
        }
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("ds".to_owned(), engine)],
            Options::default(),
        )
        .unwrap();
        let base = format!("http://{}/ds", server.address());
        server.spawn();
        let (_, page) = call("GET", &format!("{base}/search/classes"), None);
        let class = page["classes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "Painting")
            .unwrap_or_else(|| panic!("{page}"));
        class["properties"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| ["key", "title", "path"].map(|k| p[k].as_str().unwrap().to_owned()))
            .collect()
    };
    let (plain, entailed) = (properties(false), properties(true));
    for p in &plain {
        assert!(entailed.contains(p), "{p:?} is not in {entailed:?}");
    }
    let mut titles: Vec<&str> = entailed.iter().map(|p| p[1].as_str()).collect();
    assert!(titles.contains(&"creator (dct, derived)"), "{titles:?}");
    assert!(titles.contains(&"creator (up, derived)"), "{titles:?}");
    titles.sort_unstable();
    let count = titles.len();
    titles.dedup();
    assert_eq!(titles.len(), count, "{entailed:?}");
}
