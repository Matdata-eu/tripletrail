//! What the Map page needs beside the values themselves: which facets are of booleans, so that
//! it says "yes" and "no" for those only (#1636), the base IRI that the ids of the OGC API's
//! items are relative to (#1635), and each value once by its text (#1727).

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Stations with a boolean (`open`), a text that reads like one (`code`), a mix (`both`) and a
/// number that is text on five of them (`speed`: 80 on 18, 160 on 17 and "160" on 5).
fn data() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..40 {
        let on = i % 4 != 0;
        let both = if on { "true" } else { "\"unknown\"" };
        let speed = match i {
            0..5 => "\"160\"",
            5..22 => "160",
            _ => "80",
        };
        ttl.push_str(&format!(
            "ex:s{i} ex:speed {speed} ; a ex:Station ; ex:open {on} ; ex:code \"{on}\" ; ex:both {both} ; \
             geo:hasGeometry [ geo:asWKT \"POINT(4 50.{i})\"^^geo:wktLiteral ] .\n"
        ));
    }
    ttl
}

const SHAPES: &str = "@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ;
  sh:property [ sh:path ex:open ; tts:key \"open\" ; tts:facet tts:Facet-Values ] ,
    [ sh:path ex:code ; tts:key \"code\" ; tts:facet tts:Facet-Values ] ,
    [ sh:path ex:both ; tts:key \"both\" ; tts:facet tts:Facet-Values ] ,
    [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Values ] .
";

fn get(url: &str) -> Value {
    let body = ureq::get(url).call().unwrap().into_string().unwrap();
    serde_json::from_str(&body).unwrap()
}

#[test]
fn the_map_knows_booleans_and_the_base_of_the_ids() {
    for warmed in [false, true] {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
        engine.load(RdfFormat::Turtle, SHAPES.as_bytes()).unwrap();
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("ds".to_owned(), engine)],
            Options {
                threads: 2,
                base_iris: vec![("http://example.com/".to_owned(), "ds".to_owned())],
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

        for query in ["", "?bbox=3,49,5,51", "?open=true", "?color=open"] {
            let out = get(&format!("{base}/tiles/facets/Station{query}"));
            let facet = |key: &str| {
                let facets = out["facets"].as_array().unwrap();
                facets.iter().find(|f| f["key"] == key).unwrap().clone()
            };
            assert_eq!(facet("open")["boolean"], true, "{warmed} {query}: {out}");
            assert_eq!(facet("open")["values"][0]["value"], "true", "{out}");
            assert_eq!(facet("code")["values"][0]["value"], "true", "{out}");
            assert_eq!(facet("code")["boolean"], Value::Null, "{out}");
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
        let all = get(&format!("{base}/tiles/facets/Station"));
        let facets = all["facets"].as_array().unwrap();
        let both = facets.iter().find(|f| f["key"] == "both").unwrap();
        assert_eq!(both["boolean"], Value::Null, "{all}");

        let style = get(&format!("{base}/tiles/style.json"));
        assert_eq!(
            style["metadata"]["tripletrail:idBase"],
            json!("http://example.com/")
        );
    }
}
