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

/// `features` and `unlocated` add up to the list's total under the same filters, warmed or not
/// (#2536): for a line between two ends at the same place, and for geometries the map cannot
/// draw, which are empty or cannot be read. Those count as features, as they have a geometry.
#[test]
fn what_the_map_cannot_draw_is_counted_the_same_when_warmed() {
    const PREFIXES: &str = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n";
    let shapes = format!(
        "{PREFIXES}ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; tts:key \"section\" ;\n\
           tts:geometry [ sh:order 0 ; sh:path ( geo:hasGeometry geo:asWKT ) ] ,\n\
             [ sh:order 1 ; tts:lineBetween ( ( ex:start geo:hasGeometry geo:asWKT ) ( ex:end geo:hasGeometry geo:asWKT ) ) ] ;\n\
           sh:property [ sh:path ex:country ; tts:key \"country\" ; tts:facet tts:Facet-Values ] ,\n\
             [ sh:path rdfs:label ; tts:key \"label\" ; tts:facet tts:Facet-Text ] .\n"
    );
    // A and B are at the same place, D has none, and that of E is empty.
    let data = format!(
        "{PREFIXES}ex:A geo:hasGeometry [ geo:asWKT \"POINT(-9.043 38.8816)\"^^geo:wktLiteral ] .\n\
         ex:B geo:hasGeometry [ geo:asWKT \"POINT(-9.043 38.8816)\"^^geo:wktLiteral ] .\n\
         ex:C geo:hasGeometry [ geo:asWKT \"POINT(-9.1 38.9)\"^^geo:wktLiteral ] .\n\
         ex:E geo:hasGeometry [ geo:asWKT \"POINT EMPTY\"^^geo:wktLiteral ] .\n\
         ex:same a ex:Section ; rdfs:label \"line same\" ; ex:start ex:A ; ex:end ex:B ; ex:country \"PT\" .\n\
         ex:apart a ex:Section ; rdfs:label \"line apart\" ; ex:start ex:A ; ex:end ex:C ; ex:country \"PT\" .\n\
         ex:noplace a ex:Section ; rdfs:label \"line noplace\" ; ex:start ex:A ; ex:end ex:D ; ex:country \"PT\" .\n\
         ex:other a ex:Section ; rdfs:label \"line other\" ; ex:start ex:A ; ex:end ex:C ; ex:country \"ES\" .\n\
         ex:halfempty a ex:Section ; rdfs:label \"line halfempty\" ; ex:start ex:A ; ex:end ex:E ; ex:country \"PT\" .\n\
         ex:empty a ex:Section ; rdfs:label \"empty\" ; ex:country \"PT\" ;\n\
           geo:hasGeometry [ geo:asWKT \"POINT EMPTY\"^^geo:wktLiteral ] .\n\
         ex:unreadable a ex:Section ; rdfs:label \"unreadable\" ; ex:country \"PT\" ;\n\
           geo:hasGeometry [ geo:asWKT \"POINT(no\"^^geo:wktLiteral ] .\n"
    );
    let dir = tripletrail_testdir::tempdir("feature-list-undrawn");
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            admin_token: Some("t".to_owned()),
            update_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    let put = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/sections.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(&shapes)
        .unwrap();
    assert_eq!(put.status(), 200);

    let ask = |how: &str, filter: &str| {
        let query = format!("collection=section{filter}");
        let list = get(&format!("{base}/kg/tiles/features?{query}")).1;
        let facets = get(&format!("{base}/kg/tiles/facets?{query}")).1;
        let counts = &facets["collections"][0];
        let (features, unlocated) = (&counts["features"], &counts["unlocated"]);
        assert_eq!(
            features.as_u64().unwrap() + unlocated.as_u64().unwrap_or(0),
            list["total"].as_u64().unwrap(),
            "{how} {filter}: {facets} {list}"
        );
        let values: Vec<(String, u64)> = counts["facets"][0]["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["value"].as_str().unwrap().to_owned(),
                    v["count"].as_u64().unwrap(),
                )
            })
            .collect();
        (features.clone(), unlocated.clone(), values)
    };
    let filters = [
        "",
        "&country=PT",
        "&country=ES",
        "&q=line",
        "&q=empty",
        "&country=PT&q=line",
        "&bbox=-10,38,-9,39",
        "&country=PT&bbox=-10,38,-9,39",
    ];
    let all = |how: &str| filters.map(|f| ask(how, f));
    let cold = all("cold");
    let values = |pt: u64| vec![("PT".to_owned(), pt), ("ES".to_owned(), 1)];
    assert_eq!(cold[1], (json!(5), json!(1), values(5)));
    let warmed = || {
        let done = handle.warm_map("kg").unwrap();
        assert!(!done.contains("failed"), "{done}");
    };
    warmed();
    assert_eq!(all("warmed"), cold);

    // The index brought up to date after a write knows them too.
    let update = |text: &str| {
        ureq::post(&format!("{base}/kg/update"))
            .set("Authorization", "Bearer t")
            .set("Content-Type", "application/sparql-update")
            .send_string(&format!("PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#> {text}"))
            .unwrap();
        warmed();
    };
    update(
        "INSERT DATA { ex:later a ex:Section ; ex:country \"PT\" ; geo:hasGeometry ex:g . ex:g geo:asWKT \"LINESTRING EMPTY\"^^geo:wktLiteral }",
    );
    assert_eq!(
        ask("written", "&country=PT"),
        (json!(6), json!(1), values(6))
    );
    update(
        "DELETE DATA { ex:g geo:asWKT \"LINESTRING EMPTY\"^^geo:wktLiteral } ; INSERT DATA { ex:g geo:asWKT \"POINT(-9.05 38.89)\"^^geo:wktLiteral }",
    );
    assert_eq!(ask("moved", "&country=PT"), (json!(6), json!(1), values(6)));
    update("DELETE DATA { ex:later geo:hasGeometry ex:g }");
    assert_eq!(
        ask("taken away", "&country=PT"),
        (json!(5), json!(2), values(5))
    );
}
