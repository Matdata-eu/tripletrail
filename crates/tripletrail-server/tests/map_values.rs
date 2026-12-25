//! What the Map page needs of the facets' values: each value once by its text (#1727).

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Stations with a speed: 80 on 18, 160 on 17 and the text "160" on 5.
fn data() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..40 {
        let speed = match i {
            0..5 => "\"160\"",
            5..22 => "160",
            _ => "80",
        };
        ttl.push_str(&format!(
            "ex:s{i} ex:speed {speed} ; a ex:Station ; \
             geo:hasGeometry [ geo:asWKT \"POINT(4 50.{i})\"^^geo:wktLiteral ] .\n"
        ));
    }
    ttl
}

const SHAPES: &str = "@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ;
  sh:property [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Values ] .
";

fn get(url: &str) -> Value {
    let body = ureq::get(url).call().unwrap().into_string().unwrap();
    serde_json::from_str(&body).unwrap()
}

#[test]
fn a_value_in_two_datatypes_is_listed_once() {
    for warmed in [false, true] {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
        engine.load(RdfFormat::Turtle, SHAPES.as_bytes()).unwrap();
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("ds".to_owned(), engine)],
            Options {
                threads: 2,
                ..Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}/ds", server.address());
        let handle = server.handle();
        server.spawn();
        if warmed {
            let done = handle.warm_map("ds").unwrap();
            assert!(!done.contains("failed"), "{done}");
        }

        for query in ["", "?bbox=3,49,5,51", "?color=speed", "?speed=160"] {
            let out = get(&format!("{base}/tiles/facets/Station{query}"));
            let facets = out["facets"].as_array().unwrap();
            let speed = facets.iter().find(|f| f["key"] == "speed").unwrap();
            assert_eq!(
                speed["values"],
                json!([
                    { "value": "160", "label": null, "count": 22 },
                    { "value": "80", "label": null, "count": 18 },
                ]),
                "{warmed} {query}: {out}"
            );
        }
    }
}
