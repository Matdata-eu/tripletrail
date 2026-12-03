//! The map's `q` searches a collection's `tts:Facet-Text` values too (#820): a code such as a
//! uopid finds its feature without `--text-properties`, also at the end of a longer path, and
//! a new shape set changes what is searched without a restart.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const DATA: &str = "@prefix ex: <http://example.com/> .\n\
    @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
    @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
    ex:kvg a ex:Point ; rdfs:label \"Kongsvinger\" ; ex:uopid \"NOKVG\" ; ex:border ex:bp1 ;\n\
      geo:hasGeometry [ geo:asWKT \"POINT(12.0 60.19)\"^^geo:wktLiteral ] .\n\
    ex:osl a ex:Point ; rdfs:label \"Oslo S\" ; ex:uopid \"NOOSL\" ;\n\
      geo:hasGeometry [ geo:asWKT \"POINT(10.75 59.91)\"^^geo:wktLiteral ] .\n\
    ex:bp1 a ex:BorderPoint ; rdfs:label \"Grense Magnor\" ; ex:borderPointId \"BP42\" .\n";

fn shapes(facets: &str) -> String {
    format!(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
         ex:PointShape a sh:NodeShape ; sh:targetClass ex:Point ; tts:key \"op\" ;\n\
           tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] {facets} .\n"
    )
}

const BOTH: &str = "; sh:property [ sh:path ex:uopid ; tts:key \"uopid\" ; tts:facet tts:Facet-Text ] ,\n\
    [ sh:path ( ex:border ex:borderPointId ) ; tts:key \"border\" ; tts:facet tts:Facet-Text ]";

#[test]
fn the_map_search_finds_text_facet_values() {
    let dir = tripletrail_testdir::tempdir("text-facet-search");
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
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
    let put = |shapes: &str| {
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/rail.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(shapes)
            .unwrap();
        assert_eq!(r.status(), 200);
    };
    let json = |path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    let found = |q: &str| -> Vec<String> {
        let out = json(&format!("features?collection=op&q={q}"));
        let mut iris: Vec<String> = out["features"]
            .as_array()
            .unwrap_or_else(|| panic!("{q}: {out}"))
            .iter()
            .map(|f| f["iri"].as_str().unwrap_or_default().to_owned())
            .collect();
        iris.sort();
        iris
    };
    let kvg = vec!["http://example.com/kvg".to_owned()];

    put(&shapes(BOTH));
    // The label, as before; the code of a text facet, in any case and by a prefix.
    assert_eq!(found("Kongsvinger"), kvg);
    assert_eq!(found("NOKVG"), kvg);
    assert_eq!(found("nokv"), kvg);
    // A literal at the end of a text facet's longer path, but not the other literals of the
    // node it is on (the border point's own label).
    assert_eq!(found("BP42"), kvg);
    assert!(found("Magnor").is_empty());
    // Words from the label and a facet together.
    assert_eq!(found("Kongsvinger%20NOKVG"), kvg);
    assert!(found("Oslo%20NOKVG").is_empty());
    // The facets and the tiles filter the same way.
    assert_eq!(json("facets/op?q=NOKVG")["features"], 1);
    assert_eq!(json("facets/op?q=BP42")["features"], 1);
    // A tile, which runs its own search: a feature found by the value at the end of the
    // two-step path, and none by the other literal of the node it is on.
    let tile = |q: &str| -> Vec<u8> {
        // The tile at zoom 14 over Kongsvinger (12.0 60.19): one that sends each feature's IRI.
        let z = 14u32;
        let n = f64::from(1u32 << z);
        let x = ((12.0 + 180.0) / 360.0 * n).floor() as u32;
        let lat = 60.19f64.to_radians();
        let y = ((1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * n)
            .floor() as u32;
        let r = ureq::get(&format!("{base}/kg/tiles/op/{z}/{x}/{y}.mvt?q={q}"))
            .set("Accept-Encoding", "identity")
            .call()
            .unwrap();
        assert_eq!(r.status(), 200);
        let mut body = Vec::new();
        std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
        body
    };
    let shows = |body: &[u8]| {
        let iri = b"http://example.com/kvg";
        body.windows(iri.len()).any(|w| w == iri)
    };
    assert!(shows(&tile("")), "the tile without q");
    assert!(shows(&tile("BP42")));
    assert!(!shows(&tile("Magnor")));

    // A shape set without those facets: no longer searched, without a restart.
    put(&shapes(""));
    assert!(found("NOKVG").is_empty());
    assert!(found("BP42").is_empty());
    assert_eq!(found("Kongsvinger"), kvg);
}
