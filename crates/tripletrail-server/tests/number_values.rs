//! A number is the same however it is written (#1751): `400`, `400.0` and `400e0`, in the OGC
//! API's and the REST API's property parameters, in the map's facets and in Search's values.

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Three nodes rated 400, one of them in two ways, and one rated 6.3; `code` is a text.
const DATA: &str = r#"@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:n1 a ex:Node ; ex:rating 400e0 ; ex:code "400" ; geo:hasGeometry [ geo:asWKT "POINT(4 50)"^^geo:wktLiteral ] .
ex:n2 a ex:Node ; ex:rating "400.0"^^xsd:double, "4e2"^^xsd:double ; ex:code "400.0" ; geo:hasGeometry [ geo:asWKT "POINT(4 51)"^^geo:wktLiteral ] .
ex:n3 a ex:Node ; ex:rating 400 ; ex:code "x" ; geo:hasGeometry [ geo:asWKT "POINT(4 52)"^^geo:wktLiteral ] .
ex:n4 a ex:Node ; ex:rating "6.30"^^xsd:double ; ex:code "y" ; geo:hasGeometry [ geo:asWKT "POINT(4 53)"^^geo:wktLiteral ] .
ex:n5 a ex:Node ; ex:code "z" ; geo:hasGeometry [ geo:asWKT "POINT(4 54)"^^geo:wktLiteral ] .
"#;

const SHAPES: &str = "@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:NodeShape a sh:NodeShape ; sh:targetClass ex:Node ; tts:key \"Node\" ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ;
  sh:property [ sh:path ex:rating ; tts:key \"rating\" ; sh:datatype xsd:double ; tts:facet tts:Facet-Values ] ,
    [ sh:path ex:code ; tts:key \"code\" ; tts:facet tts:Facet-Values ] .
";

fn get(url: &str, query: &[(&str, &str)]) -> Value {
    let mut request = ureq::get(url);
    for (k, v) in query {
        request = request.query(k, v);
    }
    serde_json::from_str(&request.call().unwrap().into_string().unwrap()).unwrap()
}

#[test]
fn a_number_is_the_same_however_it_is_written() {
    for warmed in [false, true] {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
        let dir = tripletrail_testdir::tempdir("number-values");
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
        let handle = server.handle();
        server.spawn();
        ureq::put(&format!("{root}/$/datasets/ds/shapes/files/Node.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(SHAPES)
            .unwrap();
        if warmed {
            let done = handle.warm_map("ds").unwrap();
            assert!(!done.contains("failed"), "{done}");
        }

        let items = format!("{base}/ogc/collections/Node/items");
        let facets = format!("{base}/tiles/facets/Node");
        for text in ["400", "400.0", "4e2"] {
            assert_eq!(
                get(&items, &[("rating", text)])["numberMatched"],
                3,
                "{text}"
            );
            assert_eq!(get(&facets, &[("rating", text)])["features"], 3, "{text}");
            let out = get(&format!("{base}/api/v1/Node"), &[("rating", text)]);
            assert_eq!(out["@graph"].as_array().unwrap().len(), 3, "{out}");
        }
        assert_eq!(get(&items, &[("filter", "rating=400")])["numberMatched"], 3);
        // With those without a value, and with another number.
        let missing = [("rating", "400"), ("rating.missing", "true")];
        assert_eq!(get(&facets, &missing)["features"], 4);
        let two = [("rating", "400"), ("rating", "6.3")];
        assert_eq!(get(&facets, &two)["features"], 4);
        // A text stays a text.
        assert_eq!(get(&items, &[("code", "400")])["numberMatched"], 1);
        assert_eq!(get(&items, &[("code", "4e2")])["numberMatched"], 0);

        // Each number once, with every feature that has it, one with two ways to write it too.
        let ratings = json!([
            { "value": "400", "label": null, "count": 3 },
            { "value": "6.3", "label": null, "count": 1 },
        ]);
        for query in [vec![], vec![("bbox", "3,49,5,55")], vec![("rating", "400")]] {
            let out = get(&facets, &query);
            let facet = |key: &str| {
                let facets = out["facets"].as_array().unwrap();
                facets.iter().find(|f| f["key"] == key).unwrap()["values"].clone()
            };
            assert_eq!(facet("rating"), ratings, "{warmed} {query:?}: {out}");
            if query.is_empty() {
                assert_eq!(facet("code").as_array().unwrap().len(), 5, "{out}");
            }
        }
        let m = json!({"class": "Node"}).to_string();
        let out = get(
            &format!("{base}/search/values"),
            &[("m", &m), ("key", "rating")],
        );
        assert_eq!(
            out["values"],
            json!([{ "value": "400", "count": 3 }, { "value": "6.3", "count": 1 }])
        );
    }
}
