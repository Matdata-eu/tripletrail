//! The map's feature list and its extent (#447, decision record 0005): `GET
//! /{ds}/tiles/features` pages the features the filters of `/tiles/facets` keep, with the box
//! around all of them, the same whether the map was warmed (its boxes then come from the
//! facet index) or not.

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Ten stations on a line from 4.0 to 4.9 E in two graphs, two stations without a geometry,
/// four sections, and one feature that is both a station and a section.
fn data() -> String {
    let mut trig = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n",
    );
    for i in 0..10 {
        let graph = if i < 6 { "g1" } else { "g2" };
        let status = if i % 2 == 0 { "open" } else { "closed" };
        trig.push_str(&format!(
            "ex:{graph} {{ ex:s{i} a ex:Station ; rdfs:label \"Station {i}\" ; ex:status ex:{status} ; \
             geo:hasGeometry [ geo:asWKT \"POINT(4.{i} 50.{i})\"^^geo:wktLiteral ] . }}\n"
        ));
    }
    for i in 0..2 {
        trig.push_str(&format!(
            "ex:g1 {{ ex:u{i} a ex:Station ; rdfs:label \"Unlocated {i}\" ; ex:status ex:open . }}\n"
        ));
    }
    for i in 0..4 {
        trig.push_str(&format!(
            "ex:g1 {{ ex:l{i} a ex:Section ; ex:status ex:open ; \
             geo:hasGeometry [ geo:asWKT \"LINESTRING(5.{i} 51, 5.{i} 52)\"^^geo:wktLiteral ] . }}\n"
        ));
    }
    trig.push_str(
        "ex:g1 { ex:both a ex:Station , ex:Section ; rdfs:label \"Both\" ; ex:status ex:open ; \
         geo:hasGeometry [ geo:asWKT \"POINT(3 49)\"^^geo:wktLiteral ] . }\n",
    );
    trig
}

/// A server on the data, warmed or not.
fn served(warmed: bool) -> String {
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::TriG, data().as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    if warmed {
        let done = handle.warm_map("kg").unwrap();
        assert!(!done.contains("failed"), "{done}");
    }
    base
}

fn get(url: &str) -> (u16, Value) {
    match ureq::get(url).call() {
        Ok(r) => (
            r.status(),
            serde_json::from_str(&r.into_string().unwrap()).unwrap(),
        ),
        Err(ureq::Error::Status(code, r)) => (code, Value::String(r.into_string().unwrap())),
        Err(e) => panic!("{e}"),
    }
}

fn iris(answer: &Value) -> Vec<String> {
    answer["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let iri = f["iri"].as_str().unwrap();
            format!(
                "{}:{}",
                f["collection"].as_str().unwrap(),
                iri.trim_start_matches("http://example.com/")
            )
        })
        .collect()
}

/// Features plus those without a geometry, of each collection the facets count.
fn facet_total(base: &str, query: &str) -> u64 {
    let facets = get(&format!("{base}/kg/tiles/facets?{query}")).1;
    facets["collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["features"].as_u64().unwrap() + c["unlocated"].as_u64().unwrap_or(0))
        .sum()
}

#[test]
fn the_list_pages_what_the_facets_count() {
    for warmed in [false, true] {
        let base = served(warmed);
        let list = |query: &str| {
            let (code, out) = get(&format!("{base}/kg/tiles/features?{query}"));
            assert_eq!(code, 200, "{query}: {out}");
            out
        };
        let both = "collection=Station&collection=Section";

        // Collections in the order asked, then features by IRI; one row per collection a
        // feature is in; those without a geometry listed without a place.
        let all = list(&format!("{both}&limit=500"));
        assert_eq!(all["total"], 18, "{all}");
        assert_eq!(all["total"], facet_total(&base, both), "warmed {warmed}");
        let mut stations: Vec<String> = (0..10).map(|i| format!("Station:s{i}")).collect();
        stations.insert(0, "Station:both".to_owned());
        stations.extend(["Station:u0".to_owned(), "Station:u1".to_owned()]);
        let mut expected = stations.clone();
        expected.push("Section:both".to_owned());
        expected.extend((0..4).map(|i| format!("Section:l{i}")));
        assert_eq!(iris(&all), expected, "warmed {warmed}");
        let first = &all["features"][1];
        assert_eq!(
            first,
            &json!({
                "iri": "http://example.com/s0",
                "collection": "Station",
                "class": "http://example.com/Station",
                "label": "Station 0",
                "lon": 4.0,
                "lat": 50.0,
            })
        );
        let unlocated = &all["features"][11];
        assert_eq!(unlocated["label"], "Unlocated 0");
        assert!(unlocated["lon"].is_null() && unlocated["lat"].is_null());
        // A line's place: the centre of its box.
        assert_eq!(all["features"][14]["lon"], 5.0);
        assert_eq!(all["features"][14]["lat"], 51.5);
        // The box around every located feature kept.
        assert_eq!(all["bbox"], json!([3.0, 49.0, 5.3, 52.0]));

        // Pages: the same rows in turn, across the collections, with the same total and box.
        let mut paged = Vec::new();
        for offset in (0..18).step_by(4) {
            let page = list(&format!("{both}&limit=4&offset={offset}"));
            assert_eq!(page["total"], 18);
            assert_eq!(page["limit"], 4);
            assert_eq!(page["offset"], offset);
            assert_eq!(page["bbox"], all["bbox"]);
            paged.extend(iris(&page));
        }
        assert_eq!(paged, expected);
        let last = list(&format!("{both}&limit=4&offset=16"));
        assert_eq!(iris(&last).len(), 2);
        let past = list(&format!("{both}&offset=50"));
        assert_eq!(past["features"], json!([]));
        assert_eq!(past["total"], 18);
        // 100 by default.
        assert_eq!(list(both)["limit"], 100);

        // The facets' filters, as they count them.
        for filter in [
            "bbox=4.15,50.15,4.55,50.55",
            "bbox=2,48,4.25,50.25",
            "graph=http://example.com/g2",
            "status=http%3A%2F%2Fexample.com%2Fopen",
            "Station.status=http%3A%2F%2Fexample.com%2Fclosed",
            "status=http%3A%2F%2Fexample.com%2Fopen&bbox=4.15,50.15,4.55,50.55",
            "graph=http://example.com/g2&bbox=4.15,50.15,4.75,50.75",
            "q=Station",
        ] {
            let query = format!("{both}&{filter}&limit=500");
            let out = list(&query);
            assert_eq!(
                out["total"],
                facet_total(&base, &format!("{both}&{filter}")),
                "warmed {warmed}, {filter}: {out}"
            );
            assert_eq!(
                out["features"].as_array().unwrap().len() as u64,
                out["total"]
            );
        }
        // A box keeps only located features, and the extent is theirs.
        let boxed = list(&format!("{both}&bbox=4.15,50.15,4.55,50.55"));
        assert_eq!(
            iris(&boxed),
            ["Station:s2", "Station:s3", "Station:s4", "Station:s5"],
            "warmed {warmed}"
        );
        assert_eq!(boxed["bbox"], json!([4.2, 50.2, 4.5, 50.5]));
        let open = list(&format!(
            "{both}&status=http%3A%2F%2Fexample.com%2Fopen&bbox=4.15,50.15,4.55,50.55"
        ));
        assert_eq!(iris(&open), ["Station:s2", "Station:s4"], "warmed {warmed}");
        let in_graph = list(&format!(
            "{both}&graph=http://example.com/g2&bbox=4.15,50.15,4.75,50.75"
        ));
        assert_eq!(
            iris(&in_graph),
            ["Station:s6", "Station:s7"],
            "warmed {warmed}"
        );
        // None kept: no box.
        let none = list("collection=Station&bbox=10,10,11,11");
        assert_eq!(
            (none["total"].clone(), none["bbox"].clone()),
            (json!(0), Value::Null)
        );
        let only_unlocated = list("collection=Station&q=Unlocated");
        assert_eq!(only_unlocated["total"], 2);
        assert!(only_unlocated["bbox"].is_null());

        // Refused: too many, not a number, no collection, an unknown one.
        for (query, code) in [
            (format!("{both}&limit=501"), 400),
            (format!("{both}&limit=ten"), 400),
            (format!("{both}&offset=-1"), 400),
            (String::new(), 400),
            ("collection=Nope".to_owned(), 404),
        ] {
            assert_eq!(
                get(&format!("{base}/kg/tiles/features?{query}")).0,
                code,
                "{query}"
            );
        }
        assert_eq!(list(&format!("{both}&limit=500"))["total"], 18);
    }
}
