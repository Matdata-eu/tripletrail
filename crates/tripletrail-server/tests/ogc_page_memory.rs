//! An OGC API items page of a collection with many facets, one of them along a path to a value
//! few triples hold, stays within the query memory (#1282). A test file of its own: the limit is
//! for the whole process.

use serde_json::Value;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Features of the store and of the page, plain facets of each, and parts of each in either
/// direction: as RINF's sections of line, whose corridor (a value of 5 triples, along the
/// sections' parts) was read for every section of the store when a page read all its facets in
/// one query, and from 200 features needed more than the default 512 MiB.
const FEATURES: usize = 3_000;
const PAGE: usize = 200;
const PLAIN: usize = 40;
const PARTS: usize = 4;

/// The query memory of the test: a page read as one query of all its facets needed more.
const MEMORY: usize = 1 << 20;

#[test]
fn a_page_of_many_facets_stays_within_the_query_memory() {
    let dir = tripletrail_testdir::tempdir("ogc-page-memory");
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:g {\n",
    );
    for i in 0..FEATURES {
        ttl.push_str(&format!(
            "ex:f{i} a ex:Section ; geo:hasGeometry [ geo:asWKT \"POINT({} {})\"^^geo:wktLiteral ]",
            i % 60,
            i / 60
        ));
        for p in 0..PLAIN {
            ttl.push_str(&format!(" ; ex:p{p} \"v{}\"", (i + p) % 5));
        }
        ttl.push_str(" .\n");
        // Parts named from the section and parts naming it, each in a TEN-T entry: the
        // sections of `i % 3 == 0` only in the first, which alone names a corridor.
        for k in 0..PARTS {
            let tent = if i.is_multiple_of(3) { 0 } else { 1 + k % 2 };
            ttl.push_str(&format!(
                "ex:f{i} ex:hasPart ex:a{i}_{k} . ex:a{i}_{k} ex:tent ex:t{tent} .\n\
                 ex:b{i}_{k} ex:isPartOf ex:f{i} . ex:b{i}_{k} ex:tent ex:t{tent} .\n"
            ));
        }
    }
    ttl.push_str(
        "ex:t0 ex:level \"core\" ; ex:corridor \"North Sea\" .\n\
         ex:t1 ex:level \"comprehensive\" .\n\
         ex:t2 ex:level \"comprehensive\" .\n}\n",
    );
    let mut shapes = String::from(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix ex: <http://example.com/> .\n\
         <urn:my:sections> a sh:NodeShape ; sh:targetClass ex:Section ;\n\
           tts:key \"Section\" ; sh:name \"Sections\" ;\n\
           tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ]",
    );
    for p in 0..PLAIN {
        shapes.push_str(&format!(
            " ;\n  sh:property [ sh:path ex:p{p} ; tts:key \"p{p}\" ; tts:facet tts:Facet-Values ]"
        ));
    }
    for key in ["corridor", "level"] {
        shapes.push_str(&format!(
            " ;\n  sh:property [ sh:path ( [ sh:alternativePath ( ex:hasPart [ sh:inversePath ex:isPartOf ] ) ] \
             [ sh:alternativePath ( ( ex:tent ex:{key} ) ex:{key} ) ] ) ; \
             tts:key \"{key}\" ; tts:facet tts:Facet-Values ]"
        ));
    }
    shapes.push_str(" .\n");
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::TriG, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let admin = |method: &str, path: &str| {
        ureq::request(method, &format!("{base}/$/datasets/kg/shapes{path}"))
            .set("Authorization", "Bearer t")
    };
    admin("POST", "/customise").call().unwrap();
    if let Err(ureq::Error::Status(code, r)) =
        admin("PUT", "/files/Section.ttl").send_string(&shapes)
    {
        panic!("{code}: {}", r.into_string().unwrap());
    }

    tripletrail::set_query_memory(MEMORY);
    let url = format!("{base}/kg/ogc/collections/Section/items?f=json&limit={PAGE}");
    let page: Value = match ureq::get(&url).call() {
        Ok(r) => serde_json::from_str(&r.into_string().unwrap()).unwrap(),
        Err(ureq::Error::Status(code, r)) => panic!("{code}: {}", r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    };
    let features = page["features"].as_array().unwrap();
    assert_eq!(features.len(), PAGE);
    // Every feature of the page has all its facets, as before.
    for feature in features {
        let id = feature["id"].as_str().unwrap();
        let i: usize = id[id.rfind('f').unwrap() + 1..].parse().unwrap();
        let properties = &feature["properties"];
        for p in 0..PLAIN {
            assert_eq!(
                properties[format!("p{p}")],
                format!("v{}", (i + p) % 5),
                "{feature}"
            );
        }
        if i.is_multiple_of(3) {
            assert_eq!(properties["corridor"], "North Sea", "{feature}");
            assert_eq!(properties["level"], "core", "{feature}");
        } else {
            assert!(properties["corridor"].is_null(), "{feature}");
            assert_eq!(properties["level"], "comprehensive", "{feature}");
        }
    }
}
