//! Finding resources by their labels (#142): `/{ds}/search/labels`.

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

fn start() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         ex:o1 a ex:Operator ; rdfs:label \"Paris Transport\" .\n\
         ex:pn a ex:Station ; rdfs:label \"Paris Nord\" .\n\
         ex:pn3 a ex:Station ; rdfs:label \"Paris Nord Poste 3\" .\n\
         ex:ge a ex:Station ; rdfs:label \"Gent-Sint-Pieters\"@nl, \"Gand-Saint-Pierre\"@fr .\n\
         ex:koln a ex:Station ; rdfs:label \"Köln Hbf\" .\n\
         ex:liege a ex:Station ; rdfs:label \"Lie\u{300}ge-Guillemins\" .\n",
    );
    for i in 0..12 {
        ttl.push_str(&format!(
            "ex:sig{i} a ex:Signal ; rdfs:label \"Paris signal {i}\" .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn search(base: &str, query: &str) -> Value {
    let r = ureq::get(&format!("{base}/kg/search/labels?{query}"))
        .call()
        .unwrap();
    assert_eq!(r.content_type(), "application/json");
    serde_json::from_str(&r.into_string().unwrap()).unwrap()
}

fn labels(answer: &Value) -> Vec<&str> {
    answer["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["label"].as_str().unwrap())
        .collect()
}

/// `geometry=true` keeps the resources an `area` can name, before the 5 of a class are taken (#1669).
#[test]
fn labels_of_resources_with_a_geometry() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:z a ex:Stop ; rdfs:label \"Stop far\" ; geo:hasGeometry [ geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral ] .\n\
         ex:direct a ex:Zone ; rdfs:label \"Stop zone\" ; geo:asWKT \"POINT(4 51)\"^^geo:wktLiteral .\n",
    );
    for i in 0..10 {
        ttl.push_str(&format!("ex:a{i} a ex:Stop ; rdfs:label \"Stop {i}\" .\n"));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let placed = search(&base, "q=stop&geometry=true");
    let mut found = labels(&placed);
    found.sort_unstable();
    assert_eq!(found, ["Stop far", "Stop zone"], "{placed}");
    assert_eq!(labels(&search(&base, "q=stop&geometry=false")).len(), 6);
    assert!(labels(&search(&base, "q=nothing&geometry=true")).is_empty());
    match ureq::get(&format!("{base}/kg/search/labels?q=stop&geometry=yes")).call() {
        Err(ureq::Error::Status(400, r)) => {
            assert!(r.into_string().unwrap().contains("true or false"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn resources_are_found_by_their_labels() {
    let base = start();

    // Every word, the last as a prefix (so it works while typing); the closest labels first.
    let found = search(&base, "q=paris+no");
    assert_eq!(
        labels(&found),
        ["Paris Nord", "Paris Nord Poste 3"],
        "{found}"
    );
    let first = &found["results"][0];
    assert_eq!(first["iri"], "http://example.com/pn");
    assert_eq!(first["class"], "Station");
    assert_eq!(
        first["describe"],
        format!("{base}/kg/describe?iri=http%3A%2F%2Fexample.com%2Fpn")
    );
    assert_eq!(
        first["record"],
        format!("{base}/kg/api/v1/Station/http%3A%2F%2Fexample.com%2Fpn")
    );
    // The classes to search in come along, for a picker.
    let classes: Vec<&str> = found["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    for class in ["Operator", "Signal", "Station"] {
        assert!(classes.contains(&class), "{classes:?}");
    }

    // Case and accents aside, any language.
    assert_eq!(labels(&search(&base, "q=KOLN")), ["Köln Hbf"]);
    assert_eq!(labels(&search(&base, "q=gand")), ["Gand-Saint-Pierre"]);
    // The accent as a character of its own, in the label (#1769) and in the search.
    for q in ["q=liege", "q=Li%C3%A8ge", "q=lie%CC%80ge%20gui"] {
        assert_eq!(
            labels(&search(&base, q)),
            ["Lie\u{300}ge-Guillemins"],
            "{q}"
        );
    }

    // At most 5 of a class unless a class is asked for.
    let paris = search(&base, "q=paris");
    let of = |answer: &Value, class: &str| {
        answer["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["class"] == class)
            .count()
    };
    assert_eq!(of(&paris, "Signal"), 5, "{paris}");
    assert_eq!(of(&paris, "Station"), 2);
    assert_eq!(of(&paris, "Operator"), 1);
    let signals = search(&base, "q=paris&class=Signal&limit=8");
    assert_eq!(of(&signals, "Signal"), 8, "{signals}");
    assert_eq!(signals["results"].as_array().unwrap().len(), 8);
    let by_iri = search(
        &base,
        "q=paris&class=http%3A%2F%2Fexample.com%2FOperator,Station",
    );
    assert_eq!(by_iri["results"].as_array().unwrap().len(), 3, "{by_iri}");

    // Nothing for words no label has, or no words at all.
    assert!(labels(&search(&base, "q=zurich")).is_empty());
    assert!(labels(&search(&base, "q=%22%7D+")).is_empty());

    // Wrong requests.
    let status = |query: &str| match ureq::get(&format!("{base}/kg/search/labels?{query}")).call() {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(s, _)) => s,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(status(""), 400);
    assert_eq!(status("q=paris&limit=0"), 400);
    assert_eq!(status("q=paris&limit=101"), 400);
    assert_eq!(status("q=paris&class=Nothing"), 404);
    assert!(matches!(
        ureq::get(&format!("{base}/kg/search/other?q=x")).call(),
        Err(ureq::Error::Status(404, _))
    ));
    assert!(matches!(
        ureq::post(&format!("{base}/kg/search/labels?q=x")).call(),
        Err(ureq::Error::Status(405, _))
    ));
}

// The search builder (#142): `/{ds}/search/classes`, `/search/results` and `/search/sparql`,
// on the user guide's sample network.

fn network() -> String {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            include_bytes!("../../../docs/guide/data/network.ttl").as_slice(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn find(base: &str, model: &Value, limit: Option<&str>) -> (u16, Value, String) {
    let mut request =
        ureq::get(&format!("{base}/net/search/results")).query("m", &model.to_string());
    if let Some(limit) = limit {
        request = request.query("limit", limit);
    }
    match request.call() {
        Ok(r) => {
            let body = r.into_string().unwrap();
            (200, serde_json::from_str(&body).unwrap(), body)
        }
        Err(ureq::Error::Status(code, r)) => (code, Value::Null, r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

fn ids(answer: &Value) -> Vec<String> {
    answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            r["iri"]
                .as_str()
                .unwrap()
                .rsplit('#')
                .next()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn the_builder_lists_classes_and_their_properties() {
    let base = network();
    let r = ureq::get(&format!("{base}/net/search/classes"))
        .call()
        .unwrap();
    assert_eq!(r.content_type(), "application/json");
    let answer: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    let classes = answer["classes"].as_array().unwrap();
    let section = classes.iter().find(|c| c["id"] == "Section").unwrap();
    assert_eq!(section["class"], "https://example.org/rail#Section");
    assert_eq!(section["count"], 12);
    let kinds: Vec<(&str, &str)> = section["properties"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["key"].as_str().unwrap(), p["kind"].as_str().unwrap()))
        .collect();
    for want in [
        ("electrified", "boolean"),
        ("from", "reference"),
        ("lengthKm", "number"),
        ("line", "text"),
        ("maxSpeed", "number"),
    ] {
        assert!(kinds.contains(&want), "{want:?} in {kinds:?}");
    }
    let from = section["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "from")
        .unwrap();
    assert_eq!(from["target"], "Station");
    // Every section has a length, so the generated shape says `sh:minCount 1`; but generated
    // shapes constrain no write, so no key is required (#576).
    assert!(
        section["properties"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["required"] == false),
        "{section}"
    );
    let station = classes.iter().find(|c| c["id"] == "Station").unwrap();
    assert_eq!(station["count"], 10);
}

// A class whose geometry comes through a link (#1378): each mast stands on a section, and is
// drawn with the section's geometry. The link stays a reference (a column, a filter and a
// facet), and the class names its Map page layer so that Search can draw it.
#[test]
fn a_link_that_leads_to_the_geometry_is_a_reference_and_the_class_has_a_map() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            include_bytes!("../../../docs/guide/data/network.ttl").as_slice(),
        )
        .unwrap();
    let mut masts = String::from(
        "@prefix ex: <https://example.org/rail#> . \
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n",
    );
    for (i, section) in ["S02", "S02", "S05"].iter().enumerate() {
        masts.push_str(&format!(
            "ex:M{i} a ex:Mast ; rdfs:label \"Mast {i}\" ; ex:heightM {i} ; ex:onSection ex:{section} .\n"
        ));
    }
    engine.load(RdfFormat::Turtle, masts.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let answer: Value = ureq::get(&format!("{base}/net/search/classes"))
        .call()
        .unwrap()
        .into_string()
        .map(|t| serde_json::from_str(&t).unwrap())
        .unwrap();
    let classes = answer["classes"].as_array().unwrap();
    let mast = classes.iter().find(|c| c["id"] == "Mast").unwrap();
    assert_eq!(mast["geometry"], true, "{mast}");
    let on = mast["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "onSection")
        .unwrap();
    assert_eq!(on["kind"], "reference", "{on}");
    assert_eq!(on["target"], "Section", "{on}");
    // The Map page's layer of the class, also for a caller that may not write.
    let layers: Value = ureq::get(&format!("{base}/net/ogc/collections"))
        .call()
        .unwrap()
        .into_string()
        .map(|t| serde_json::from_str(&t).unwrap())
        .unwrap();
    let ids: Vec<&str> = layers["collections"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    let map = mast["map"].as_str().expect("the class names its layer");
    assert!(ids.contains(&map), "{map} in {ids:?}");
    let section = classes.iter().find(|c| c["id"] == "Section").unwrap();
    assert!(section["map"].is_string(), "{section}");
    // The link filters like any reference.
    let (code, found, body) = {
        let model = json!({"class": "Mast", "where": [
            {"key": "onSection", "op": "is", "value": "https://example.org/rail#S02"}]});
        match ureq::get(&format!("{base}/net/search/results"))
            .query("m", &model.to_string())
            .call()
        {
            Ok(r) => {
                let body = r.into_string().unwrap();
                (200, serde_json::from_str::<Value>(&body).unwrap(), body)
            }
            Err(ureq::Error::Status(code, r)) => (code, Value::Null, r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    assert_eq!(code, 200, "{body}");
    assert_eq!(ids_of(&found), vec!["M0", "M1"], "{body}");
    // Its values are listed with their counts, for the facet.
    let values: Value = ureq::get(&format!("{base}/net/search/values"))
        .query("m", &json!({"class": "Mast"}).to_string())
        .query("key", "onSection")
        .call()
        .unwrap()
        .into_string()
        .map(|t| serde_json::from_str(&t).unwrap())
        .unwrap();
    let counts: Vec<(String, u64)> = values["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["value"]
                    .as_str()
                    .unwrap()
                    .rsplit('#')
                    .next()
                    .unwrap()
                    .to_owned(),
                v["count"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        counts,
        vec![("S02".to_owned(), 2), ("S05".to_owned(), 1)],
        "{values}"
    );
}

fn ids_of(answer: &Value) -> Vec<String> {
    ids(answer)
}

#[test]
fn builder_searches_give_the_expected_resources() {
    let base = network();
    let cases: Vec<(Value, Vec<&str>)> = vec![
        // Numbers, and a reference picked from the list (an IRI).
        (
            json!({"class": "Section", "where": [
                {"key": "maxSpeed", "op": "gt", "value": "120"},
                {"key": "from", "op": "is", "value": "https://example.org/rail#BXS"}]}),
            vec!["S08", "S09"],
        ),
        (
            json!({"class": "Section", "where": [{"key": "maxSpeed", "op": "between", "value": "100..150"}]}),
            vec!["S06", "S11", "S12"],
        ),
        (
            json!({"class": "Section", "where": [{"key": "maxSpeed", "op": "eq", "value": 300}]}),
            vec!["S07"],
        ),
        (
            json!({"class": "Section", "where": [{"key": "lengthKm", "op": "le", "value": "2"}]}),
            vec!["S01", "S02"],
        ),
        (
            json!({"class": "Section", "where": [
                {"key": "maxSpeed", "op": "ge", "value": "160"},
                {"key": "maxSpeed", "op": "lt", "value": "300"},
                {"key": "lengthKm", "op": "ne", "value": "30"}]}),
            vec!["S03", "S04", "S08", "S10"],
        ),
        // "any": either condition may hold.
        (
            json!({"class": "Section", "where": [
                {"any": [{"key": "maxSpeed", "op": "ge", "value": 300},
                         {"key": "electrified", "op": "false"}]},
                {"key": "lengthKm", "op": "gt", "value": 50}]}),
            vec!["S07", "S12"],
        ),
        (
            json!({"class": "Section", "where": [
                {"any": [{"key": "from", "op": "is", "value": "https://example.org/rail#BXS"},
                         {"key": "to", "op": "is", "value": "https://example.org/rail#BXS"}]}]}),
            vec!["S01", "S08", "S09"],
        ),
        (
            json!({"class": "Station", "where": [
                {"any": [{"key": "code", "op": "missing"}, {"key": "label", "op": "starts", "value": "nam"}]}]}),
            vec!["NAM"],
        ),
        // Booleans and text.
        (
            json!({"class": "Section", "where": [{"key": "electrified", "op": "false"}]}),
            vec!["S12"],
        ),
        (
            json!({"class": "Section", "where": [{"key": "line", "op": "starts", "value": "16"}]}),
            vec!["S09", "S10"],
        ),
        (
            json!({"class": "Section", "where": [{"key": "line", "op": "is", "value": "25"}]}),
            vec!["S03", "S04"],
        ),
        // Labels ignore case; resources come in label order.
        (
            json!({"class": "Station", "where": [{"key": "label", "op": "contains", "value": "BRUS"}]}),
            vec!["BXC", "BXN", "BXS"],
        ),
        (
            json!({"class": "Station", "where": [{"key": "code", "op": "missing"}]}),
            vec![],
        ),
        (
            json!({"class": "Station", "where": [{"key": "code", "op": "exists"}]}),
            // By label: Leuven before Liège.
            vec![
                "ANT", "BXC", "BXN", "BXS", "GNT", "LV", "LG", "MEC", "NAM", "OTN",
            ],
        ),
    ];
    for (model, want) in cases {
        let (code, answer, body) = find(&base, &model, None);
        assert_eq!(code, 200, "{model}: {body}");
        assert_eq!(ids(&answer), want, "{model}");
        assert_eq!(answer["count"], want.len(), "{model}");
        assert_eq!(answer["more"], false, "{model}");
    }
}

#[test]
fn builder_results_carry_columns_values_and_the_sparql() {
    let base = network();
    let model = json!({"class": "Section", "where": [
        {"key": "maxSpeed", "op": "gt", "value": "120"},
        {"key": "from", "op": "is", "value": "https://example.org/rail#BXS"}],
        "show": ["lengthKm", "electrified"]});
    let (_, answer, _) = find(&base, &model, None);
    let columns: Vec<&str> = answer["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    assert_eq!(columns, ["maxSpeed", "from", "lengthKm", "electrified"]);
    let first = &answer["rows"][0];
    assert_eq!(first["iri"], "https://example.org/rail#S08");
    assert_eq!(
        first["describe"],
        format!("{base}/net/describe?iri=https%3A%2F%2Fexample.org%2Frail%23S08")
    );
    assert_eq!(first["values"]["maxSpeed"], 160);
    assert_eq!(first["values"]["lengthKm"], 55);
    assert_eq!(first["values"]["electrified"], true);
    assert_eq!(
        first["values"]["from"]["iri"],
        "https://example.org/rail#BXS"
    );
    assert_eq!(first["values"]["from"]["label"], "Brussels-South");

    // The same search as SPARQL, which gives the same resources.
    let r = ureq::get(&format!("{base}/net/search/sparql"))
        .query("m", &model.to_string())
        .call()
        .unwrap();
    assert!(r.content_type().starts_with("application/sparql-query"));
    let sparql = r.into_string().unwrap();
    assert_eq!(sparql, answer["sparql"].as_str().unwrap());
    let r = ureq::post(&format!("{base}/net/query"))
        .set("Content-Type", "application/sparql-query")
        .set("Accept", "application/sparql-results+json")
        .send_string(&sparql)
        .unwrap();
    let results: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    let found: Vec<&str> = results["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["s"]["value"].as_str().unwrap())
        .collect();
    assert_eq!(
        found,
        [
            "https://example.org/rail#S08",
            "https://example.org/rail#S09"
        ]
    );
}

/// Numbers of more than 15 digits come as they are stored (#2270), as the REST API gives them.
#[test]
fn builder_results_keep_all_digits_of_a_number() {
    let numbers = [
        "12345678901234567890",
        "123456789012345678.123456789",
        "9007199254740993",
        "0.0000001",
        "4",
    ];
    let data: String = numbers
        .iter()
        .enumerate()
        .map(|(i, n)| format!("<http://x/{i}> a <http://x/Measure> ; <http://x/value> {n} .\n"))
        .collect();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let model = json!({"class": "Measure", "where": [], "show": ["value"]});
    let (_, _, body) = find(&base, &model, None);
    let csv = ureq::get(&format!("{base}/net/search/results"))
        .query("m", &model.to_string())
        .query("f", "csv")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    for n in numbers {
        assert!(body.contains(&format!("\"value\":{n}}}")), "{n}: {body}");
        assert!(csv.contains(&format!(",{n}\r\n")), "{n}: {csv}");
    }
}

#[test]
fn builder_results_are_limited_and_counted() {
    let base = network();
    let model = json!({"class": "Section"});
    let (_, answer, _) = find(&base, &model, Some("5"));
    assert_eq!(ids(&answer), ["S01", "S02", "S03", "S04", "S05"]);
    assert_eq!(answer["count"], 12);
    assert_eq!(answer["more"], true);
    let (_, answer, _) = find(&base, &model, Some("12"));
    assert_eq!(answer["rows"].as_array().unwrap().len(), 12);
    assert_eq!(answer["more"], false);
}

/// #1777: a year compares as a number, a month as a date, and a comparison that no value of a
/// key can meet is refused.
#[test]
fn years_and_months_are_no_text() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix ex: <http://example.org/> . @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            ex:p1 a ex:Painting ; ex:year "1650"^^xsd:gYear ; ex:seen "2026-04"^^xsd:gYearMonth ; ex:note "a" ; ex:sold true .
            ex:p2 a ex:Painting ; ex:year "1920"^^xsd:gYear ; ex:seen "2026-06"^^xsd:gYearMonth ; ex:note "b" ; ex:sold false .
            ex:p3 a ex:Painting ; ex:year "1700Z"^^xsd:gYear ; ex:mixed 5 .
            ex:p4 a ex:Painting ; ex:year "-0044"^^xsd:gYear ; ex:mixed "five" .
            "#
            .as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let (_, _, classes) = get(&format!("{base}/net/search/classes"), &[]);
    let classes: Value = serde_json::from_str(&classes).unwrap();
    let kind = |key: &str| {
        classes["classes"][0]["properties"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["key"] == key)
            .unwrap()["kind"]
            .clone()
    };
    assert_eq!(kind("year"), "year");
    assert_eq!(kind("seen"), "date");
    let of = |key: &str, op: &str, value: &str| {
        let m = json!({"class": "Painting", "where": [{"key": key, "op": op, "value": value}]});
        find(&base, &m, None)
    };
    let count = |key: &str, op: &str, value: &str| {
        let (code, answer, body) = of(key, op, value);
        assert_eq!(code, 200, "{key} {op} {value}: {body}");
        answer["count"].as_u64().unwrap()
    };
    assert_eq!(count("year", "gt", "1900"), 1);
    assert_eq!(count("year", "between", "1600..1700"), 2);
    assert_eq!(count("year", "eq", "1700"), 1);
    assert_eq!(count("year", "ne", "1700"), 3);
    assert_eq!(count("year", "lt", "0"), 1);
    assert_eq!(count("seen", "after", "2026-05"), 1);
    assert_eq!(count("seen", "before", "2026-05"), 1);
    // The number among a key's mixed values is found; a text, a date or a boolean is no number.
    assert_eq!(count("mixed", "ge", "5"), 1);
    for (key, says) in [("note", "contains"), ("seen", "before"), ("sold", "true")] {
        for (op, value) in [("gt", "1900"), ("eq", "5"), ("between", "1..2")] {
            let (code, _, body) = of(key, op, value);
            assert_eq!(code, 422, "{key} {op}: {body}");
            assert!(body.contains(says), "{body}");
        }
    }
    // The bars of the year facet.
    let m = json!({"class": "Painting", "where": [{"key": "year", "op": "gt", "value": 0}]});
    let bars = suggest(&base, &m, &[("key", "year"), ("buckets", "3")]);
    assert_eq!(bars["kind"], "year");
    assert_eq!(
        (&bars["min"], &bars["max"]),
        (&json!(1650.0), &json!(1920.0))
    );
    let counts: Vec<_> = bars["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["count"].as_u64().unwrap())
        .collect();
    assert_eq!(counts, [2, 0, 1]);
}

#[test]
fn bad_builder_searches_are_refused() {
    let base = network();
    for (model, code, says) in [
        (json!({"class": "Nope"}), 404, "No class Nope"),
        (
            json!({"class": "Section", "where": [{"key": "nope", "op": "eq", "value": "1"}]}),
            422,
            "no key nope",
        ),
        (
            json!({"class": "Section", "where": [{"key": "maxSpeed", "op": "ge", "value": "abc"}]}),
            422,
            "needs a number",
        ),
        (
            json!({"class": "Section", "where": [{"key": "to", "op": "is", "value": "Liège"}]}),
            422,
            "not an IRI",
        ),
        (
            json!({"class": "Section", "where": [{"key": "maxSpeed", "op": "nearby", "value": "1"}]}),
            422,
            "",
        ),
        (
            json!({"class": "Section", "where": vec![json!({"key": "line", "op": "exists"}); 21]}),
            422,
            "at most 20",
        ),
        (json!({"where": []}), 400, "no class"),
        (
            json!({"class": "Section", "where": [{"any": []}]}),
            422,
            "1 to 10",
        ),
        (
            json!({"class": "Section", "where": [{"any": [{"any": [{"key": "line", "op": "exists"}]}]}]}),
            422,
            "do not nest",
        ),
    ] {
        let (got, _, body) = find(&base, &model, None);
        assert_eq!(got, code, "{model}: {body}");
        assert!(body.contains(says), "{model}: {body}");
    }
    let err = ureq::get(&format!("{base}/net/search/results"))
        .call()
        .unwrap_err();
    assert!(matches!(err, ureq::Error::Status(400, _)));
    let err = ureq::get(&format!("{base}/net/search/results?m=not+json"))
        .call()
        .unwrap_err();
    assert!(matches!(err, ureq::Error::Status(400, _)));
    let err = ureq::get(&format!("{base}/net/search/nothing"))
        .call()
        .unwrap_err();
    assert!(matches!(err, ureq::Error::Status(404, _)));
}

fn suggest(base: &str, model: &Value, params: &[(&str, &str)]) -> Value {
    let mut request =
        ureq::get(&format!("{base}/net/search/values")).query("m", &model.to_string());
    for (k, v) in params {
        request = request.query(k, v);
    }
    serde_json::from_str(&request.call().unwrap().into_string().unwrap()).unwrap()
}

fn pairs(answer: &Value) -> Vec<(String, u64)> {
    answer["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            let name = v["label"].as_str().unwrap_or(v["value"].as_str().unwrap());
            (name.to_owned(), v["count"].as_u64().unwrap())
        })
        .collect()
}

#[test]
fn values_are_suggested_with_their_counts() {
    let base = network();
    let all = json!({"class": "Section"});
    // The most frequent first, then by value.
    let speeds = suggest(&base, &all, &[("key", "maxSpeed")]);
    assert_eq!(speeds["kind"], "number");
    assert_eq!(
        pairs(&speeds),
        [
            ("160".into(), 6),
            ("120".into(), 3),
            ("50".into(), 2),
            ("300".into(), 1)
        ]
    );
    // A reference comes with its label; `q` matches the label.
    let from = suggest(&base, &all, &[("key", "from"), ("q", "brus")]);
    assert_eq!(
        pairs(&from),
        [
            ("Brussels-South".into(), 3),
            ("Brussels-North".into(), 2),
            ("Brussels-Central".into(), 1)
        ]
    );
    assert_eq!(from["values"][0]["value"], "https://example.org/rail#BXS");
    assert_eq!(from["values"][0]["iri"], true);
    // The other conditions narrow the values; the one at `at` does not.
    let fast = json!({"class": "Section", "where": [
        {"key": "maxSpeed", "op": "ge", "value": 160},
        {"key": "line", "op": "is", "value": "nothing like it"}]});
    let lines = suggest(&base, &fast, &[("key", "line"), ("at", "1")]);
    assert_eq!(
        pairs(&lines),
        [
            ("161".into(), 2),
            ("25".into(), 2),
            ("2".into(), 1),
            ("36".into(), 1),
            ("50A".into(), 1)
        ]
    );
    // limit, and whether there are more.
    let two = suggest(&base, &all, &[("key", "maxSpeed"), ("limit", "2")]);
    assert_eq!(two["values"].as_array().unwrap().len(), 2);
    assert_eq!(two["more"], true);
    assert_eq!(speeds["more"], false);
    // Refusals.
    for (params, code) in [
        (vec![("key", "nope")], 422),
        (vec![("key", "hasGeometry")], 422),
        (vec![("key", "line"), ("limit", "0")], 400),
        (vec![("key", "line"), ("at", "x")], 400),
        (vec![], 400),
    ] {
        let mut request =
            ureq::get(&format!("{base}/net/search/values")).query("m", &all.to_string());
        for (k, v) in &params {
            request = request.query(k, v);
        }
        match request.call() {
            Err(ureq::Error::Status(got, _)) => assert_eq!(got, code, "{params:?}"),
            other => panic!("{params:?}: {:?}", other.map(|r| r.status())),
        }
    }
}

#[test]
fn exists_and_missing_work_inside_an_or_group() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               ex:a a ex:Thing ; ex:n 1 ; ex:note \"x\" .\n\
               ex:b a ex:Thing ; ex:n 2 .\n\
               ex:c a ex:Thing ; ex:n 3 .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let ids = |answer: &Value| -> Vec<String> {
        answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r["iri"]
                    .as_str()
                    .unwrap()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    for (any, want) in [
        // Only a has a note: the exists branch adds a, not every thing.
        (
            json!([{"key": "note", "op": "exists"}, {"key": "n", "op": "ge", "value": 3}]),
            vec!["a", "c"],
        ),
        // b and c have none: the missing branch adds them.
        (
            json!([{"key": "note", "op": "missing"}, {"key": "n", "op": "eq", "value": 1}]),
            vec!["a", "b", "c"],
        ),
        (
            json!([{"key": "note", "op": "missing"}, {"key": "n", "op": "gt", "value": 5}]),
            vec!["b", "c"],
        ),
    ] {
        let model = json!({"class": "Thing", "where": [{"any": any}]});
        let (code, answer, body) = find(&base, &model, None);
        assert_eq!(code, 200, "{model}: {body}");
        assert_eq!(ids(&answer), want, "{model}");
    }
}

#[test]
fn a_search_keeps_to_a_map_area() {
    let base = network();
    let brussels = json!([4.30, 50.82, 4.40, 50.87]);
    // Stations in the area, alone or with conditions; the box may be given as text too.
    let (status, found, body) = find(&base, &json!({"class": "Station", "area": brussels}), None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(ids(&found), ["BXC", "BXN", "BXS"]);
    assert_eq!(found["count"], 3);
    assert!(found["sparql"].as_str().unwrap().contains("sfIntersects"));
    let (_, found, _) = find(
        &base,
        &json!({"class": "https://example.org/rail#Station", "area": "4.30,50.82,4.40,50.87",
            "where": [{"key": "code", "op": "starts", "value": "bxn"}]}),
        None,
    );
    assert_eq!(ids(&found), ["BXN"]);
    // Lines that cross it, and the values suggested within it.
    let (_, found, _) = find(&base, &json!({"class": "Section", "area": brussels}), None);
    let sections = ids(&found);
    assert!(
        sections.starts_with(&["S01".to_owned(), "S02".to_owned()]),
        "{sections:?}"
    );
    assert!(!sections.contains(&"S07".to_owned()), "{sections:?}");
    let speeds = suggest(
        &base,
        &json!({"class": "Section", "where": [], "area": brussels}),
        &[("key", "maxSpeed")],
    );
    let counted: u64 = pairs(&speeds).iter().map(|(_, n)| n).sum();
    assert_eq!(counted, sections.len() as u64);
    // Outside everything, nothing; a bad box, or a class with no geometry, is refused.
    let (_, found, _) = find(
        &base,
        &json!({"class": "Station", "area": [10, 10, 11, 11]}),
        None,
    );
    assert_eq!(found["count"], 0);
    let (status, _, _) = find(
        &base,
        &json!({"class": "Station", "area": [4, 51, 5]}),
        None,
    );
    assert_eq!(status, 400);
    let kg = start();
    let r = ureq::get(&format!("{kg}/kg/search/results"))
        .query(
            "m",
            &json!({"class": "Station", "area": brussels}).to_string(),
        )
        .call();
    match r {
        Err(ureq::Error::Status(code, r)) => {
            assert_eq!(code, 422);
            assert!(r.into_string().unwrap().contains("no geometry"));
        }
        other => panic!("{:?}", other.map(|r| r.status())),
    }
}

#[test]
fn columns_show_every_value_of_a_property() {
    // Lines run through several stations, and carry several names; the columns do not
    // multiply each other's rows.
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         ex:a a ex:Station ; rdfs:label \"Zottegem\" .\n\
         ex:b a ex:Station ; rdfs:label \"Brugge\" .\n\
         ex:c a ex:Station ; rdfs:label \"Charleroi\" .\n\
         ex:l1 a ex:Line ; rdfs:label \"L1\" ; ex:via ex:c, ex:a, ex:b ; ex:alias \"one\", \"first\" .\n\
         ex:l2 a ex:Line ; rdfs:label \"L2\" ; ex:via ex:b ; ex:alias \"two\" .\n\
         ex:l3 a ex:Line ; rdfs:label \"L3\" .\n",
    );
    for i in 0..12 {
        ttl.push_str(&format!("ex:l1 ex:code \"c{i:02}\" .\n"));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let (status, found, body) = find(
        &base,
        &json!({"class": "Line", "show": ["via", "alias", "code"]}),
        None,
    );
    assert_eq!(status, 200, "{body}");
    let rows = found["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let via = |row: &Value| -> Vec<String> {
        row["values"]["via"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["label"].as_str().unwrap().to_owned())
            .collect()
    };
    // In label order, not IRI order.
    assert_eq!(via(&rows[0]), ["Brugge", "Charleroi", "Zottegem"]);
    assert_eq!(rows[0]["values"]["alias"], json!(["first", "one"]));
    let codes = rows[0]["values"]["code"].as_array().unwrap();
    assert_eq!(codes.len(), 10);
    assert_eq!(codes[0], "c00");
    assert_eq!(rows[0]["moreValues"], json!({"code": 2}));
    assert_eq!(via(&rows[1]), ["Brugge"]);
    assert_eq!(rows[1].get("moreValues"), None);
    assert_eq!(rows[2]["values"]["via"], json!([]));
    assert_eq!(found["count"], 3);
    // The search's SPARQL leaves them to a query of their own; the Query page's has them all.
    assert!(
        !found["sparql"].as_str().unwrap().contains("ex:via")
            && !found["sparql"]
                .as_str()
                .unwrap()
                .contains("example.com/via")
    );
    let whole = ureq::get(&format!("{base}/net/search/sparql"))
        .query("m", &json!({"class": "Line", "show": ["via"]}).to_string())
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(whole.contains("GROUP_CONCAT(DISTINCT STR(?c0)"), "{whole}");
}

/// `--text-properties` (#188) reaches every dataset that `*` names: those served at start and
/// one created over the admin API while the server runs.
#[test]
fn text_properties_for_every_dataset_reach_one_created_later() {
    let code = tripletrail::oxigraph::model::NamedNode::new("http://example.com/code").unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "<http://example.com/a> <http://example.com/code> \"startcode\" .".as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            text_properties: vec![("*".to_owned(), code)],
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let found = |ds: &str, word: &str| -> String {
        let q = format!(
            "PREFIX text: <http://jena.apache.org/text#> SELECT ?s WHERE {{ ?s text:query (<http://example.com/code> \"{word}\") }}"
        );
        ureq::post(&format!("{base}/{ds}/query"))
            .set("Content-Type", "application/sparql-query")
            .set("Accept", "text/csv")
            .send_string(&q)
            .unwrap_or_else(|e| panic!("{}", e.into_response().unwrap().into_string().unwrap()))
            .into_string()
            .unwrap()
    };
    assert!(found("kg", "startcode").contains("http://example.com/a"));
    let created = ureq::post(&format!("{base}/$/datasets?dbName=fresh&dbType=mem"))
        .call()
        .unwrap();
    assert!(created.status() < 300);
    ureq::post(&format!("{base}/fresh/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(
            r#"INSERT DATA { <http://example.com/f> <http://example.com/code> "freshcode" }"#,
        )
        .unwrap();
    assert!(found("fresh", "freshcode").contains("http://example.com/f"));
}

// The Records grid (#81): a search sorted by a key, filtered by its label, paged by `offset`,
// and downloaded as CSV; and the describe view read for the forms reader.

fn get(url: &str, query: &[(&str, &str)]) -> (u16, String, String) {
    let mut request = ureq::get(url);
    for (k, v) in query {
        request = request.query(k, v);
    }
    match request.call() {
        Ok(r) => {
            let kind = r.content_type().to_owned();
            (200, kind, r.into_string().unwrap())
        }
        Err(ureq::Error::Status(code, r)) => (code, String::new(), r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn records_are_sorted_paged_filtered_and_downloaded() {
    let base = network();
    let url = format!("{base}/net/search/results");
    // The longest sections first; equal lengths by label (here the IRI); a page further on.
    let m = json!({"class": "Section", "show": ["lengthKm"], "sort": {"key": "lengthKm", "desc": true}});
    let (code, _, body) = get(&url, &[("m", &m.to_string()), ("limit", "3")]);
    assert_eq!(code, 200, "{body}");
    let answer: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(ids(&answer), ["S07", "S11", "S12"]);
    let (_, _, body) = get(
        &url,
        &[("m", &m.to_string()), ("limit", "3"), ("offset", "1")],
    );
    let answer: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(ids(&answer), ["S11", "S12", "S08"]);
    assert_eq!(answer["offset"], 1);
    assert_eq!(answer["count"], 12);
    // Ascending, as a plain key.
    let up = json!({"class": "Section", "show": ["lengthKm"], "sort": "lengthKm"});
    let (_, _, body) = get(&url, &[("m", &up.to_string()), ("limit", "2")]);
    assert_eq!(ids(&serde_json::from_str(&body).unwrap()), ["S01", "S02"]);
    // The label filter, case aside.
    let q = json!({"class": "Station", "q": "brussels"});
    let (_, _, body) = get(&url, &[("m", &q.to_string())]);
    let answer: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(answer["count"], 3);
    assert_eq!(ids(&answer), ["BXC", "BXN", "BXS"]);
    // `ids`: only those resources (#1494), with the other conditions too.
    let only = json!({"class": "Station", "ids": ["https://example.org/rail#BXC", "https://example.org/rail#LV"]});
    let (_, _, body) = get(&url, &[("m", &only.to_string())]);
    let answer: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(answer["count"], 2);
    assert_eq!(ids(&answer), ["BXC", "LV"]);
    let both = json!({"class": "Station", "q": "brussels", "ids": ["https://example.org/rail#BXC", "https://example.org/rail#LV"]});
    let (_, _, body) = get(&url, &[("m", &both.to_string())]);
    assert_eq!(ids(&serde_json::from_str(&body).unwrap()), ["BXC"]);
    let bad = json!({"class": "Station", "ids": ["not an iri"]});
    assert_eq!(get(&url, &[("m", &bad.to_string())]).0, 422);
    // The model as a form in a POST body: 1,000 ids make an address too long for most proxies.
    let many: Vec<String> = (0..1000)
        .map(|i| format!("https://example.org/rail#none-{i:04}"))
        .chain(["https://example.org/rail#BXC".to_owned()])
        .skip(1)
        .collect();
    let model = json!({"class": "Station", "ids": many}).to_string();
    assert!(model.len() > 30_000);
    let answer: Value = serde_json::from_str(
        &ureq::post(&url)
            .send_form(&[("m", &model), ("limit", "5")])
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(answer["count"], 1);
    assert_eq!(ids(&answer), ["BXC"]);
    let too_many = json!({"class": "Station", "ids": (0..1001).map(|i| format!("urn:x:{i}")).collect::<Vec<_>>()});
    assert_eq!(
        ureq::post(&url)
            .send_form(&[("m", &too_many.to_string())])
            .unwrap_err()
            .into_response()
            .unwrap()
            .status(),
        422
    );
    // CSV: the IRI, the label, a column per key.
    let (code, kind, csv) = get(&url, &[("m", &q.to_string()), ("f", "csv")]);
    assert_eq!(code, 200);
    assert!(kind.starts_with("text/csv"), "{kind}");
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines[0], "iri,label");
    assert_eq!(lines[1], "https://example.org/rail#BXC,Brussels-Central");
    assert_eq!(lines.len(), 4);
    // Refused: an unknown sort key, an offset too far, an unknown format.
    let bad = json!({"class": "Section", "sort": "nope"});
    assert_eq!(get(&url, &[("m", &bad.to_string())]).0, 422);
    assert_eq!(
        get(&url, &[("m", &m.to_string()), ("offset", "99999999")]).0,
        400
    );
    assert_eq!(get(&url, &[("m", &m.to_string()), ("f", "xml")]).0, 400);
}

/// #1789: a CSV without a `limit` has every row, not the first 100 of a page.
#[test]
fn a_csv_without_a_limit_has_all_rows() {
    let engine = Engine::new_tripletrail();
    let turtle: String = (0..250)
        .map(|i| format!("<urn:t{i}> a <http://example.com/Thing> .\n"))
        .collect();
    engine.load(RdfFormat::Turtle, turtle.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let url = format!("http://{}/net/search/results", server.address());
    server.spawn();
    let m = json!({"class": "Thing"}).to_string();
    let lines = |params: &[(&str, &str)]| {
        let (code, _, csv) = get(&url, params);
        assert_eq!(code, 200, "{csv}");
        csv.lines().count() - 1
    };
    assert_eq!(lines(&[("m", &m), ("f", "csv")]), 250);
    assert_eq!(lines(&[("m", &m), ("f", "csv"), ("limit", "20")]), 20);
    let (_, _, page) = get(&url, &[("m", &m)]);
    let page: Value = serde_json::from_str(&page).unwrap();
    assert_eq!(page["rows"].as_array().unwrap().len(), 100);
}

#[test]
fn the_describe_view_reads_for_the_forms_reader() {
    let base = network();
    let url = format!("{base}/net/describe");
    let iri = "https://example.org/rail#S01";
    let (code, _, body) = get(
        &url,
        &[("iri", iri), ("format", "view"), ("reader", "forms")],
    );
    assert_eq!(code, 200, "{body}");
    let view: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(view["iri"], iri);
    assert!(!view["groups"].as_array().unwrap().is_empty());
    let (code, _, body) = get(&url, &[("iri", iri), ("format", "view"), ("reader", "map")]);
    assert_eq!(code, 400, "{body}");
}

/// A class's count in `/search/classes` is the records its grid can show (#577): in the
/// default graph, or in every graph where the default graph is their union; the same number
/// as the search's results and the OGC API's `numberMatched`. SHACL's own classes are left out.
#[test]
fn class_counts_follow_the_graphs_a_query_reads() {
    let ttl = "@prefix ex: <http://example.com/> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:a a ex:Station ; rdfs:label \"A\" ; geo:hasGeometry [ geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral ] .\n\
         ex:b a ex:Station ; rdfs:label \"B\" ; geo:hasGeometry [ geo:asWKT \"POINT(5 50)\"^^geo:wktLiteral ] .\n";
    let extra = "<http://example.com/x> a <http://example.com/Station> ; \
         <http://www.w3.org/2000/01/rdf-schema#label> \"X\" ; \
         <http://www.opengis.net/ont/geosparql#hasGeometry> [ <http://www.opengis.net/ont/geosparql#asWKT> \
         \"POINT(6 50)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> ] .\n\
         <urn:shape> a <http://www.w3.org/ns/shacl#NodeShape> .\n";
    let get = |url: &str| -> Value {
        serde_json::from_str(&ureq::get(url).call().unwrap().into_string().unwrap()).unwrap()
    };
    for union in [false, true] {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        engine
            .load(
                RdfFormat::TriG,
                format!("<urn:extra> {{ {extra} }}").as_bytes(),
            )
            .unwrap();
        engine.set_union_default_graph(union);
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            Options::default(),
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        let expected = if union { 3 } else { 2 };
        let classes = get(&format!("{base}/kg/search/classes"));
        let classes = classes["classes"].as_array().unwrap();
        let station = classes
            .iter()
            .find(|c| c["class"] == "http://example.com/Station")
            .unwrap_or_else(|| panic!("{classes:?}"));
        assert_eq!(station["count"], expected, "union {union}: {station}");
        let id = station["id"].as_str().unwrap();
        assert!(
            !classes
                .iter()
                .any(|c| c["class"].as_str().unwrap().contains("shacl")),
            "{classes:?}"
        );
        let m = form_urlencoded::byte_serialize(json!({"class": id}).to_string().as_bytes())
            .collect::<String>();
        let results = get(&format!("{base}/kg/search/results?m={m}"));
        assert_eq!(results["count"], expected, "union {union}");
        let items = get(&format!("{base}/kg/ogc/collections/{id}/items?f=json"));
        assert_eq!(items["numberMatched"], expected, "union {union}");
        // The REST index says what each class's list gives (#1738).
        let index = get(&format!("{base}/kg/api/v1"));
        let datasets = index["datasets"].as_array().unwrap();
        assert!(datasets.iter().any(|d| d["count"] == expected), "{index}");
        for d in datasets {
            let list = get(d["href"].as_str().unwrap());
            let listed = list["@graph"].as_array().unwrap().len();
            assert_eq!(d["count"], listed, "union {union}: {d}");
        }
    }
}

/// A search over `count` assets named `Track A-0` … with every seventh `Track b-…`, on `/assets`.
fn assets(count: usize) -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n",
    );
    for i in 0..count {
        let track = if i % 7 == 0 { "b" } else { "A" };
        ttl.push_str(&format!(
            "ex:a{i} a ex:Asset ; rdfs:label \"Asset {i}\" ; ex:track \"Track {track}-{i}\" .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("assets".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn count(base: &str, model: &Value) -> Result<u64, (u16, String)> {
    match ureq::get(&format!("{base}/assets/search/results"))
        .query("m", &model.to_string())
        .query("limit", "3")
        .call()
    {
        Ok(r) => {
            let answer: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
            assert!(answer["rows"].as_array().unwrap().len() <= 3, "{answer}");
            Ok(answer["count"].as_u64().unwrap())
        }
        Err(ureq::Error::Status(code, r)) => Err((code, r.into_string().unwrap())),
        Err(e) => panic!("{e}"),
    }
}

// Find and replace on the Records grid (#1154) previews how many records it changes with a
// search: `has` finds the text as typed, case and all, `matches` a regular expression.
#[test]
fn find_and_replace_counts_its_records_among_thousands() {
    const N: usize = 3_000;
    let base = assets(N);
    let only = |op: &str, value: &str| json!({"class": "Asset", "where": [{"key": "track", "op": op, "value": value}], "show": ["track"]});
    let sevenths = (0..N).filter(|i| i % 7 == 0).count() as u64;
    let started = std::time::Instant::now();
    assert_eq!(count(&base, &only("has", "Track b-")), Ok(sevenths));
    assert_eq!(
        count(&base, &only("has", "Track B-")),
        Ok(0),
        "has keeps the case"
    );
    assert_eq!(
        count(&base, &only("contains", "Track B-")),
        Ok(sevenths),
        "contains does not"
    );
    assert_eq!(
        count(&base, &only("has", "k A")),
        Ok(N as u64 - sevenths),
        "spaces count"
    );
    let ending_in_5 = (0..N).filter(|i| i % 7 != 0 && i % 10 == 5).count() as u64;
    assert_eq!(
        count(&base, &only("matches", r"^Track A-\d*5$")),
        Ok(ending_in_5)
    );
    assert_eq!(
        count(&base, &only("matches", r"(?i)^track b")),
        Ok(sevenths)
    );
    // With the grid's filter on top: the count is of the filtered records only.
    let filtered = json!({"class": "Asset", "q": "asset 1", "where": [
        {"key": "track", "op": "matches", "value": r"-1\d*$"}]});
    let labels = (0..N).filter(|i| i.to_string().starts_with('1')).count() as u64;
    assert_eq!(count(&base, &filtered), Ok(labels));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "{:?} for seven counts over {N} records",
        started.elapsed()
    );

    let wide = "[ -\u{10FFFF}]";
    for (value, says) in [
        ("Track (", "no regular expression"),
        ("", "Give a value"),
        (&format!("(?i){}", wide.repeat(3_000)), "large classes"),
    ] {
        let (code, body) = count(&base, &only("matches", value)).unwrap_err();
        assert_eq!(code, 422, "{body}");
        assert!(body.contains(says), "{body}");
    }
}

/// A class larger than the profile's sample (#1293): a key with one value on every record is
/// single, so the Records page sorts it; one with two values on a record past the sample is a
/// list.
#[test]
fn keys_of_a_class_larger_than_the_sample_are_single() {
    let base = network();
    let mut data = String::from("PREFIX ex: <https://example.org/rail#>\nINSERT DATA {\n");
    for i in 1000..1250 {
        data.push_str(&format!(
            "ex:S{i} a ex:Section ; ex:line \"X\" ; ex:lengthKm {} ; ex:maxSpeed 80 .\n",
            i - 990
        ));
    }
    // A second line on one section.
    data.push_str("ex:S1249 ex:line \"Y\" .\n}");
    ureq::post(&format!("{base}/net/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(&data)
        .unwrap();
    let answer: Value = serde_json::from_str(
        &ureq::get(&format!("{base}/net/search/classes"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    let section = answer["classes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "Section")
        .unwrap();
    assert_eq!(section["count"], 262);
    let single = |key: &str| {
        section["properties"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["key"] == key)
            .unwrap_or_else(|| panic!("{key} in {section}"))["single"]
            .clone()
    };
    assert_eq!(single("lengthKm"), true);
    assert_eq!(single("maxSpeed"), true);
    assert_eq!(single("line"), false);
    // And a sort on it works.
    let (status, sorted, body) = find(
        &base,
        &json!({"class": "Section", "show": ["lengthKm"], "sort": {"key": "lengthKm", "desc": true}}),
        Some("2"),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(ids(&sorted), ["S1249", "S1248"]);
}

/// A number key's values in buckets for the facet's bar chart (#1270): `buckets=N` on
/// `/search/values` gives the range, the resources with a value, and a count per equal-width
/// bucket, each the count a `between` of that bucket finds; with one value per resource they
/// sum to the total. The other conditions narrow them, and a small whole-number range gets a
/// bucket per value.
#[test]
fn number_values_come_in_buckets() {
    let base = network();
    let all = json!({"class": "Section", "where": [], "show": []});
    let answer = suggest(&base, &all, &[("key", "maxSpeed"), ("buckets", "5")]);
    assert_eq!(answer["kind"], "number", "{answer}");
    assert_eq!(answer["min"], 50.0, "{answer}");
    assert_eq!(answer["max"], 300.0, "{answer}");
    assert_eq!(answer["total"], 12, "{answer}");
    let buckets = answer["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 5);
    let counts: Vec<u64> = buckets
        .iter()
        .map(|b| b["count"].as_u64().unwrap())
        .collect();
    assert_eq!(counts.iter().sum::<u64>(), 12, "{answer}");
    // The other conditions narrow them.
    let fast = json!({"class": "Section", "where": [{"key": "maxSpeed", "op": "ge", "value": "200"}], "show": []});
    let narrowed = suggest(&base, &fast, &[("key", "maxSpeed"), ("buckets", "5")]);
    assert_eq!(narrowed["total"], 1, "{narrowed}");
    // ... unless `at` leaves that condition out, as a facet asks for its own key.
    let own = suggest(
        &base,
        &fast,
        &[("key", "maxSpeed"), ("buckets", "5"), ("at", "0")],
    );
    assert_eq!(own["total"], 12, "{own}");

    // A section with two lengths counts in both their buckets, as between finds it.
    ureq::post(&format!("{base}/net/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(
            "PREFIX ex: <https://example.org/rail#>\nINSERT DATA { ex:S01 ex:lengthKm 63 }",
        )
        .unwrap();
    let lengths = suggest(&base, &all, &[("key", "lengthKm"), ("buckets", "4")]);
    let buckets = lengths["buckets"].as_array().unwrap();
    let sum: u64 = buckets.iter().map(|b| b["count"].as_u64().unwrap()).sum();
    assert_eq!(sum, lengths["total"].as_u64().unwrap() + 1, "{lengths}");
    for (i, b) in buckets.iter().enumerate() {
        let (from, to) = (b["from"].as_f64().unwrap(), b["to"].as_f64().unwrap());
        // [from, to), the last [from, to]: between up to just under to, but for the last.
        let to = if i + 1 < buckets.len() { to - 1e-9 } else { to };
        let model = json!({"class": "Section", "where": [{"key": "lengthKm", "op": "between", "value": format!("{from}..{to}")}], "show": []});
        let (status, found, body) = find(&base, &model, Some("1"));
        assert_eq!(status, 200, "{body}");
        assert_eq!(found["count"], b["count"], "bucket {i} {b}: {body}");
    }

    // A whole-number range smaller than the buckets asked: a bucket per value.
    let speeds = json!({"class": "Section", "where": [{"key": "maxSpeed", "op": "le", "value": "52"}], "show": []});
    ureq::post(&format!("{base}/net/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(
            "PREFIX ex: <https://example.org/rail#>\nINSERT DATA { ex:S02 ex:maxSpeed 52 }",
        )
        .unwrap();
    let small = suggest(&base, &speeds, &[("key", "maxSpeed"), ("buckets", "12")]);
    let froms: Vec<f64> = small["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["from"].as_f64().unwrap())
        .collect();
    assert_eq!(froms, [50.0, 51.0, 52.0], "{small}");

    // Refused: no number, a bad count, q or limit with it.
    for (params, code) in [
        (vec![("key", "line"), ("buckets", "4")], 422),
        (vec![("key", "maxSpeed"), ("buckets", "0")], 400),
        (vec![("key", "maxSpeed"), ("buckets", "51")], 400),
        (vec![("key", "maxSpeed"), ("buckets", "4"), ("q", "1")], 400),
        (
            vec![("key", "maxSpeed"), ("buckets", "4"), ("limit", "3")],
            400,
        ),
    ] {
        let mut request =
            ureq::get(&format!("{base}/net/search/values")).query("m", &all.to_string());
        for (k, v) in &params {
            request = request.query(k, v);
        }
        match request.call() {
            Err(ureq::Error::Status(c, _)) => assert_eq!(c, code, "{params:?}"),
            other => panic!("{params:?}: {other:?}"),
        }
    }
}

/// A server on lines, areas and points in every relation to the square 4..5 by 50..51, one of
/// them without a geometry and one with two.
fn shapes_around_a_square() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         ex:zone a ex:Zone ; geo:hasGeometry [ geo:asWKT \
           \"POLYGON((4 50, 5 50, 5 51, 4 51, 4 50))\"^^geo:wktLiteral ] .\n\
         ex:unplaced a ex:Zone .\n\
         ex:rail a ex:Operator ; rdfs:label \"Rail\" .\n\
         ex:none a ex:Place ; rdfs:label \"none\" ; ex:colour \"red\" .\n",
    );
    for (name, colour, geometries) in [
        ("inside", "red", vec!["POINT(4.5 50.5)"]),
        (
            "line-inside",
            "blue",
            vec!["LINESTRING(4.2 50.2, 4.4 50.4)"],
        ),
        (
            "around",
            "red",
            vec!["POLYGON((3 49, 6 49, 6 52, 3 52, 3 49))"],
        ),
        (
            "equal",
            "blue",
            vec!["POLYGON((4 50, 5 50, 5 51, 4 51, 4 50))"],
        ),
        (
            "touching",
            "red",
            vec!["POLYGON((5 50, 6 50, 6 51, 5 51, 5 50))"],
        ),
        ("crossing", "blue", vec!["LINESTRING(3.5 50.5, 5.5 50.5)"]),
        (
            "overlapping",
            "red",
            vec!["POLYGON((4.5 50.5, 5.5 50.5, 5.5 51.5, 4.5 51.5, 4.5 50.5))"],
        ),
        ("near", "blue", vec!["POINT(5.05 50.5)"]),
        ("far", "red", vec!["POINT(10 60)"]),
        // One geometry in the square and one far from it.
        ("both", "blue", vec!["POINT(4.6 50.6)", "POINT(11 60)"]),
    ] {
        let geometries: Vec<String> = geometries
            .iter()
            .map(|w| format!("[ geo:asWKT \"{w}\"^^geo:wktLiteral ]"))
            .collect();
        ttl.push_str(&format!(
            "ex:{name} a ex:Place ; rdfs:label \"{name}\" ; ex:colour \"{colour}\" ; \
             geo:hasGeometry {} .\n",
            geometries.join(", ")
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// The names of the resources of an answer, sorted.
fn names(answer: &Value) -> Vec<String> {
    let mut names: Vec<String> = answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let iri = r["iri"].as_str().unwrap();
            iri.trim_start_matches("http://example.com/").to_owned()
        })
        .collect();
    names.sort();
    names
}

/// #1645: a search by an area takes the relations of the map, and its rows, count, facet
/// counts and SPARQL agree with each other and with the OGC API's items.
#[test]
fn a_search_takes_the_areas_and_relations_of_the_map() {
    let base = shapes_around_a_square();
    let square = "POLYGON((4 50, 5 50, 5 51, 4 51, 4 50))";
    let relations: [(&str, Option<u32>, &[&str]); 9] = [
        (
            "intersects",
            None,
            &[
                "around",
                "both",
                "crossing",
                "equal",
                "inside",
                "line-inside",
                "overlapping",
                "touching",
            ],
        ),
        ("within", None, &["both", "equal", "inside", "line-inside"]),
        ("contains", None, &["around", "equal"]),
        ("touches", None, &["touching"]),
        ("crosses", None, &["crossing"]),
        ("overlaps", None, &["overlapping"]),
        // Not `none`, which has no geometry, nor `both`, one of whose geometries is inside.
        ("disjoint", None, &["far", "near"]),
        // `near` is 3.5 km from the square.
        (
            "dwithin",
            Some(5_000),
            &[
                "around",
                "both",
                "crossing",
                "equal",
                "inside",
                "line-inside",
                "near",
                "overlapping",
                "touching",
            ],
        ),
        (
            "dwithin",
            Some(0),
            &[
                "around",
                "both",
                "crossing",
                "equal",
                "inside",
                "line-inside",
                "overlapping",
                "touching",
            ],
        ),
    ];
    for (rel, dist, expected) in relations {
        // The area as WKT, and as the resource that has that geometry.
        for area in [square, "http://example.com/zone"] {
            let mut of = json!({ "geometry": area, "rel": rel });
            let mut query = vec![("area", area.to_owned()), ("rel", rel.to_owned())];
            if let Some(d) = dist {
                of["dist"] = d.into();
                query.push(("dist", d.to_string()));
            }
            let model = json!({ "class": "Place", "area": of });
            let (status, found, body) = find(&base, &model, None);
            assert_eq!(status, 200, "{model}: {body}");
            assert_eq!(names(&found), expected, "{model}");
            assert_eq!(found["count"], expected.len(), "{model}");
            // Its facet counts: every place has one colour.
            let colours = suggest(&base, &model, &[("key", "colour")]);
            let sum: u64 = pairs(&colours).iter().map(|(_, n)| n).sum();
            assert_eq!(sum, expected.len() as u64, "{model}: {colours}");
            // The OGC API's items.
            let query: Vec<(&str, &str)> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let (status, _, items) =
                get(&format!("{base}/net/ogc/collections/Place/items"), &query);
            assert_eq!(status, 200, "{query:?}: {items}");
            let items: Value = serde_json::from_str(&items).unwrap();
            let mut ids: Vec<&str> = items["features"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    let id = f["id"].as_str().unwrap();
                    id.trim_start_matches("http://example.com/")
                })
                .collect();
            ids.sort_unstable();
            assert_eq!(ids, expected, "{query:?}");
            // The SPARQL shown, run as any query, names an IRI's geometry as WKT.
            let (status, _, sparql) = get(
                &format!("{base}/net/search/sparql"),
                &[("m", &model.to_string())],
            );
            assert_eq!(status, 200, "{sparql}");
            assert!(!sparql.contains("example.com/zone"), "{sparql}");
            // Plain GeoSPARQL, to run on another store (#1671): no function of our own.
            assert!(!sparql.contains("w3id.org/tripletrail"), "{sparql}");
            let (status, _, answer) = get(&format!("{base}/net/query"), &[("query", &sparql)]);
            assert_eq!(status, 200, "{sparql}: {answer}");
            let answer: Value = serde_json::from_str(&answer).unwrap();
            let rows = answer["results"]["bindings"].as_array().unwrap();
            assert_eq!(rows.len(), expected.len(), "{sparql}");
        }
    }
    // With a condition, and among given resources.
    let red = json!({ "class": "Place", "area": { "geometry": square, "rel": "within" },
        "where": [{ "key": "colour", "op": "is", "value": "red" }] });
    assert_eq!(names(&find(&base, &red, None).1), ["inside"]);
    let of = json!({ "class": "Place", "area": { "geometry": square, "rel": "disjoint" },
        "ids": ["http://example.com/far", "http://example.com/inside", "http://example.com/none"] });
    assert_eq!(names(&find(&base, &of, None).1), ["far"]);
}

/// #1645: a box is the same area however it is written, and may take a relation too.
#[test]
fn a_box_is_the_same_area_in_either_form() {
    let base = shapes_around_a_square();
    let answers = |area: Value| {
        let model = json!({ "class": "Place", "area": area });
        let (status, found, body) = find(&base, &model, None);
        assert_eq!(status, 200, "{model}: {body}");
        let colours = suggest(&base, &model, &[("key", "colour")]);
        (names(&found), found["count"].clone(), pairs(&colours))
    };
    for bbox in [
        json!([4, 50, 5, 51]),
        // Across the antimeridian, all but 5 to 4.9 degrees east.
        json!([5.01, 50, 4.9, 51]),
    ] {
        let plain = answers(bbox.clone());
        assert!(!plain.0.is_empty());
        let text: Vec<String> = bbox
            .as_array()
            .unwrap()
            .iter()
            .map(Value::to_string)
            .collect();
        assert_eq!(answers(json!(text.join(","))), plain);
        assert_eq!(answers(json!({ "geometry": bbox })), plain);
        assert_eq!(
            answers(json!({ "geometry": bbox, "rel": "intersects", "dist": null })),
            plain
        );
    }
    let within = answers(json!({ "geometry": [4, 50, 5, 51], "rel": "within" }));
    assert_eq!(within.0, ["both", "equal", "inside", "line-inside"]);
}

/// #1645: a mistake in an area is refused with the map's status and words, never ignored.
#[test]
fn a_bad_area_of_a_search_is_refused() {
    let base = shapes_around_a_square();
    let point = "POINT(4.5 50.5)";
    let long = format!("LINESTRING({}4 50)", "4 50, ".repeat(40_000));
    for (area, reason) in [
        (json!({ "geometry": "POLYGON((1 2" }), "not a WKT geometry"),
        (json!({ "geometry": long }), "more than 200000 bytes"),
        (
            json!({ "geometry": "http://example.com/nowhere" }),
            "no geometry",
        ),
        (
            json!({ "geometry": "http://example.com/unplaced" }),
            "no geometry",
        ),
        (json!({ "geometry": [4, 51, 5] }), "Invalid bbox"),
        (json!({ "geometry": point, "rel": "nearby" }), "rel=nearby"),
        (json!({ "geometry": point, "rel": 1 }), "rel=1"),
        (
            json!({ "geometry": point, "rel": "dwithin" }),
            "needs a dist",
        ),
        (
            json!({ "geometry": point, "dist": 5 }),
            "only with rel=dwithin",
        ),
        (
            json!({ "geometry": point, "rel": "dwithin", "dist": -1 }),
            "metres",
        ),
        (
            json!({ "geometry": point, "rel": "dwithin", "dist": 1_000_001 }),
            "metres",
        ),
        (
            json!({ "geometry": point, "rel": "dwithin", "dist": "5 km" }),
            "metres",
        ),
        (
            json!({ "geometry": point, "relation": "within" }),
            "Unknown member relation",
        ),
        (json!({ "geometry": "layer:Zone" }), "no layer"),
        (json!({ "rel": "within" }), "needs a geometry"),
        (json!({}), "needs a geometry"),
        (json!(5), "a box or an object"),
    ] {
        let model = json!({ "class": "Place", "area": area }).to_string();
        for what in ["results", "values", "sparql"] {
            // As a form: a long area does not fit in an address.
            let answer = ureq::post(&format!("{base}/net/search/{what}"))
                .send_form(&[("m", &model), ("key", "colour")]);
            let Err(ureq::Error::Status(status, r)) = answer else {
                panic!("{what} took it: {reason}");
            };
            let body = r.into_string().unwrap();
            assert_eq!(status, 400, "{what}, {reason}: {body}");
            assert!(body.contains(reason), "{what}, {reason}: {body}");
        }
    }
    // A class without a geometry, before its area is looked at.
    let (status, _, body) = find(
        &base,
        &json!({ "class": "Operator", "area": { "geometry": "http://example.com/nowhere" } }),
        None,
    );
    assert_eq!(status, 422, "{body}");
}

/// The places of a feature that has several are always in one order in the query, whatever the
/// order they were written in.
#[test]
fn an_area_of_several_places_has_one_order() {
    let queries = [["POINT(8 6)", "POINT(1 3)"], ["POINT(1 3)", "POINT(8 6)"]].map(|places| {
        let base = shapes_around_a_square();
        for place in places {
            let update = format!(
                "INSERT DATA {{ <http://example.com/pair> \
                 <http://www.opengis.net/ont/geosparql#asWKT> \
                 \"{place}\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> }}"
            );
            ureq::post(&format!("{base}/net/update"))
                .send_form(&[("update", &update)])
                .unwrap();
        }
        let area = json!({ "geometry": "http://example.com/pair" });
        let model = json!({ "class": "Place", "area": area }).to_string();
        ureq::post(&format!("{base}/net/search/sparql"))
            .send_form(&[("m", &model)])
            .unwrap()
            .into_string()
            .unwrap()
    });
    assert!(queries[0].contains("POINT(8 6)"), "{}", queries[0]);
    assert_eq!(queries[0], queries[1]);
}

/// #1645: the facet counts take a long area as a form too, as the results do.
#[test]
fn a_long_area_goes_in_a_form() {
    let base = shapes_around_a_square();
    // The square, its south side in many points.
    let mut south = String::new();
    for i in 0..5_000 {
        south.push_str(&format!("{} 50, ", 4.0 + f64::from(i) / 5_000.0));
    }
    let area =
        json!({ "geometry": format!("POLYGON(({south}5 50, 5 51, 4 51, 4 50))"), "rel": "within" });
    let model = json!({ "class": "Place", "area": area }).to_string();
    assert!(model.len() > 50_000);
    let post = |what: &str| -> Value {
        let r = ureq::post(&format!("{base}/net/search/{what}"))
            .send_form(&[("m", &model), ("key", "colour")])
            .unwrap();
        serde_json::from_str(&r.into_string().unwrap()).unwrap()
    };
    let found = post("results");
    assert_eq!(names(&found), ["both", "equal", "inside", "line-inside"]);
    let sum: u64 = pairs(&post("values")).iter().map(|(_, n)| n).sum();
    assert_eq!(sum, 4);
}

/// A server on random points, lines and polygons of two classes around Brussels, some with two
/// geometries and some with none.
fn signals_and_crossings() -> String {
    let mut seed = 7u64;
    let mut random = move |below: u64| {
        // An xorshift generator: the same data in every run.
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % below
    };
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         ex:rail a ex:Operator ; rdfs:label \"Rail\" .\n",
    );
    for (class, name, count) in [("Signal", "s", 150), ("Crossing", "c", 60)] {
        for i in 0..count {
            let kind = ["open", "closed", "planned"][random(3) as usize];
            ttl.push_str(&format!(
                "ex:{name}{i} a ex:{class} ; rdfs:label \"{name} {i}\" ; ex:kind \"{kind}\" .\n"
            ));
            let geometries = match i % 10 {
                0 => 0,
                1 => 2,
                _ => 1,
            };
            for _ in 0..geometries {
                let x = 4.0 + random(20_000) as f64 / 100_000.0;
                let y = 50.0 + random(20_000) as f64 / 100_000.0;
                let (dx, dy) = (
                    random(800) as f64 / 100_000.0,
                    random(800) as f64 / 100_000.0 + 0.0001,
                );
                let wkt = match random(3) {
                    0 => format!("POINT({x:.5} {y:.5})"),
                    1 => format!("LINESTRING({x:.5} {y:.5}, {:.5} {:.5})", x + dx, y + dy),
                    _ => format!(
                        "POLYGON(({x:.5} {y:.5}, {:.5} {y:.5}, {x:.5} {:.5}, {x:.5} {y:.5}))",
                        x + dx + 0.0001,
                        y + dy
                    ),
                };
                ttl.push_str(&format!(
                    "ex:{name}{i} geo:hasGeometry [ geo:asWKT \"{wkt}\"^^geo:wktLiteral ] .\n"
                ));
            }
        }
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// The names of the `?s` a SPARQL query answers, sorted.
fn asked(base: &str, sparql: &str) -> Vec<String> {
    let (status, _, answer) = get(&format!("{base}/net/query"), &[("query", sparql)]);
    assert_eq!(status, 200, "{sparql}: {answer}");
    let answer: Value = serde_json::from_str(&answer).unwrap();
    let mut names: Vec<String> = answer["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let iri = r["s"]["value"].as_str().unwrap();
            iri.trim_start_matches("http://example.com/").to_owned()
        })
        .collect();
    names.sort();
    names
}

/// #1677: the resources near those of another class are those that a plain GeoSPARQL query
/// finds by testing every pair, and the count, facet counts and SPARQL agree with them.
#[test]
fn a_search_keeps_the_resources_near_another_class() {
    let base = signals_and_crossings();
    let area = "POLYGON((4 50, 4.12 50, 4.12 50.12, 4 50.12, 4 50))";
    let mut kept = Vec::new();
    for dist in [0.0, 50.0, 400.0, 1_500.5] {
        for (class, other) in [("Signal", "Crossing"), ("Signal", "Signal")] {
            for (theirs, own, within) in [
                (None, None, false),
                (Some("open"), None, false),
                (Some("open"), Some("closed"), false),
                (None, None, true),
                (Some("closed"), Some("planned"), true),
            ] {
                let is = |kind: &str| json!([{ "key": "kind", "op": "is", "value": kind }]);
                let mut model = json!({ "class": class, "near": { "class": other, "dist": dist } });
                let mut test = String::new();
                if let Some(kind) = theirs {
                    model["near"]["where"] = is(kind);
                    test.push_str(&format!("?n ex:kind \"{kind}\" . "));
                }
                if let Some(kind) = own {
                    model["where"] = is(kind);
                    test.push_str(&format!("?s ex:kind \"{kind}\" . "));
                }
                if within {
                    model["area"] = json!({ "geometry": area, "rel": "within" });
                    test.push_str(&format!(
                        "?s geo:hasGeometry/geo:asWKT ?w . \
                         FILTER(geof:sfWithin(?w, \"{area}\"^^geo:wktLiteral)) "
                    ));
                }
                let expected = asked(
                    &base,
                    &format!(
                        "#pragma tt.spatial-rewrite off\n\
                         PREFIX ex: <http://example.com/>\n\
                         PREFIX geo: <http://www.opengis.net/ont/geosparql#>\n\
                         PREFIX geof: <http://www.opengis.net/def/function/geosparql/>\n\
                         SELECT DISTINCT ?s WHERE {{ \
                           ?s a ex:{class} ; geo:hasGeometry/geo:asWKT ?a . \
                           ?n a ex:{other} ; geo:hasGeometry/geo:asWKT ?b . {test} \
                           FILTER(?s != ?n) \
                           FILTER(geof:distance(?a, ?b, \
                             <http://www.opengis.net/def/uom/OGC/1.0/metre>) <= {dist:?}) }}"
                    ),
                );
                kept.push(expected.len());
                let (status, found, body) = find(&base, &model, Some("200"));
                assert_eq!(status, 200, "{model}: {body}");
                assert_eq!(names(&found), expected, "{model}");
                assert_eq!(found["count"], expected.len(), "{model}");
                // Every signal has one kind; the facet leaves out no condition here.
                let kinds = suggest(&base, &model, &[("key", "kind")]);
                let sum: u64 = pairs(&kinds).iter().map(|(_, n)| n).sum();
                assert_eq!(sum, expected.len() as u64, "{model}: {kinds}");
                let (status, _, sparql) = get(
                    &format!("{base}/net/search/sparql"),
                    &[("m", &model.to_string()), ("limit", "200")],
                );
                assert_eq!(status, 200, "{sparql}");
                assert_eq!(asked(&base, &sparql), expected, "{sparql}");
                assert!(!sparql.contains("tripletrail"), "{sparql}");
            }
        }
    }
    // The cases hold something, and not everything (135 signals have a geometry).
    assert!(
        kept.iter().filter(|n| (1..135).contains(*n)).count() > 20,
        "{kept:?}"
    );
}

/// #1677: a mistake in `near` is refused with the map's words, never ignored.
#[test]
fn a_bad_near_of_a_search_is_refused() {
    let base = signals_and_crossings();
    let open = json!([{ "key": "kind", "op": "is", "value": "open" }]);
    for (class, near, expected, reason) in [
        ("Signal", json!(5), 400, "near is an object"),
        ("Signal", json!({ "dist": 50 }), 400, "near needs a class"),
        (
            "Signal",
            json!({ "class": "Crossing" }),
            400,
            "near needs a dist",
        ),
        (
            "Signal",
            json!({ "class": "Crossing", "dist": -1 }),
            400,
            "metres, from 0 to",
        ),
        (
            "Signal",
            json!({ "class": "Crossing", "dist": 1_000_001 }),
            400,
            "metres, from 0 to",
        ),
        (
            "Signal",
            json!({ "class": "Crossing", "dist": "5 km" }),
            400,
            "metres, from 0 to",
        ),
        (
            "Signal",
            json!({ "class": "Bridge", "dist": 50 }),
            400,
            "no class Bridge",
        ),
        (
            "Signal",
            json!({ "class": "Crossing", "distance": 50 }),
            400,
            "Unknown member distance",
        ),
        (
            "Signal",
            json!({ "class": "Crossing", "dist": 50, "where": open[0] }),
            400,
            "list of conditions",
        ),
        (
            "Signal",
            json!({ "class": "Crossing", "dist": 50,
                "where": [{ "key": "colour", "op": "is", "value": "red" }] }),
            422,
            "Crossing has no key colour",
        ),
        // A class without a geometry, on either side.
        (
            "Signal",
            json!({ "class": "Operator", "dist": 50 }),
            422,
            "Operator has no geometry",
        ),
        (
            "Operator",
            json!({ "class": "Signal", "dist": 50 }),
            422,
            "Operator has no geometry",
        ),
    ] {
        let model = json!({ "class": class, "near": near }).to_string();
        for what in ["results", "values", "sparql"] {
            let (status, _, body) = get(
                &format!("{base}/net/search/{what}"),
                &[("m", &model), ("key", "kind")],
            );
            assert_eq!(status, expected, "{what}, {model}: {body}");
            assert!(body.contains(reason), "{what}, {model}: {body}");
        }
    }
    let none = json!({ "class": "Signal", "near": null });
    assert_eq!(find(&base, &none, None).0, 200);
}

/// #1679: the rows by their distance to the area or to the nearest of another class are in the
/// order of a plain GeoSPARQL query, with its distances, and pages neither repeat nor skip rows.
#[test]
fn a_search_is_sorted_by_distance() {
    let base = signals_and_crossings();
    // To the millimetre: the last digit is lost in reading the JSON.
    let mm = |metres: f64| (metres * 1000.0).round() as u64;
    let zone = "POLYGON((4.05 50.05, 4.12 50.05, 4.12 50.12, 4.05 50.12, 4.05 50.05))";
    let far = json!({ "geometry": zone, "rel": "disjoint" });
    let around = json!({ "geometry": zone, "rel": "dwithin", "dist": 6_000 });
    let near = json!({ "class": "Crossing", "dist": 2_500,
        "where": [{ "key": "kind", "op": "is", "value": "open" }] });
    let to_zone = format!("BIND(\"{zone}\"^^geo:wktLiteral AS ?b)");
    let to_open = "?n a ex:Crossing ; ex:kind \"open\" ; geo:hasGeometry/geo:asWKT ?b .";
    for (model, side, other, most) in [
        (json!({ "area": far }), "area", to_zone.as_str(), None),
        (json!({ "area": around }), "area", &to_zone, Some(6_000)),
        (json!({ "near": near }), "near", to_open, Some(2_500)),
        // Both: each side sorts, and the other only keeps.
        (
            json!({ "near": near, "area": { "geometry": [4, 50, 5, 51] } }),
            "near",
            to_open,
            Some(2_500),
        ),
    ] {
        for desc in [false, true] {
            let mut model = model.clone();
            model["class"] = "Signal".into();
            model["sort"] = json!({ "distance": side, "desc": desc });
            let (status, _, answer) = get(
                &format!("{base}/net/query"),
                &[(
                    "query",
                    &format!(
                        "#pragma tt.spatial-rewrite off\n\
                         PREFIX ex: <http://example.com/>\n\
                         PREFIX geo: <http://www.opengis.net/ont/geosparql#>\n\
                         PREFIX geof: <http://www.opengis.net/def/function/geosparql/>\n\
                         PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>\n\
                         SELECT ?s (MIN(?m) AS ?d) WHERE {{ \
                           ?s a ex:Signal ; rdfs:label ?l ; geo:hasGeometry/geo:asWKT ?a . {other} \
                           BIND(geof:distance(?a, ?b, \
                             <http://www.opengis.net/def/uom/OGC/1.0/metre>) AS ?m) }} \
                         GROUP BY ?s ?l {} ORDER BY {}(?d) LCASE(?l)",
                        match (most, side) {
                            (Some(most), _) => format!("HAVING(MIN(?m) <= {most})"),
                            // Disjoint.
                            (None, _) => "HAVING(MIN(?m) > 0)".to_owned(),
                        },
                        if desc { "DESC" } else { "ASC" },
                    ),
                )],
            );
            assert_eq!(status, 200, "{answer}");
            let answer: Value = serde_json::from_str(&answer).unwrap();
            let expected: Vec<(String, u64)> = answer["results"]["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    (
                        r["s"]["value"].as_str().unwrap().to_owned(),
                        mm(r["d"]["value"].as_str().unwrap().parse().unwrap()),
                    )
                })
                .collect();
            assert!(expected.len() > 20, "{model}: {}", expected.len());
            let rows = |found: &Value| -> Vec<(String, u64)> {
                let row = |r: &Value| {
                    (
                        r["iri"].as_str().unwrap().to_owned(),
                        mm(r["distance"].as_f64().unwrap()),
                    )
                };
                found["rows"].as_array().unwrap().iter().map(row).collect()
            };
            let (status, found, body) = find(&base, &model, Some("200"));
            assert_eq!(status, 200, "{model}: {body}");
            assert_eq!(rows(&found), expected, "{model}");
            assert_eq!(found["count"], expected.len(), "{model}");
            // In pages: within 6 km, many are in the zone, all at 0.
            let mut paged = Vec::new();
            while paged.len() < expected.len() {
                let (status, _, page) = get(
                    &format!("{base}/net/search/results"),
                    &[
                        ("m", &model.to_string()),
                        ("limit", "7"),
                        ("offset", &paged.len().to_string()),
                    ],
                );
                assert_eq!(status, 200, "{page}");
                let page = rows(&serde_json::from_str(&page).unwrap());
                assert!(!page.is_empty());
                paged.extend(page);
            }
            assert_eq!(paged, expected, "{model}");
            // The facets count the same resources, and the SPARQL shown gives this order.
            let kinds = suggest(&base, &model, &[("key", "kind")]);
            let sum: u64 = pairs(&kinds).iter().map(|(_, n)| n).sum();
            assert_eq!(sum, expected.len() as u64, "{model}");
            let (_, _, sparql) = get(
                &format!("{base}/net/search/sparql"),
                &[("m", &model.to_string()), ("limit", "200")],
            );
            let (status, _, answer) = get(&format!("{base}/net/query"), &[("query", &sparql)]);
            assert_eq!(status, 200, "{sparql}: {answer}");
            let answer: Value = serde_json::from_str(&answer).unwrap();
            let shown: Vec<&str> = answer["results"]["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["s"]["value"].as_str().unwrap())
                .collect();
            let iris: Vec<&str> = expected.iter().map(|(iri, _)| iri.as_str()).collect();
            assert_eq!(shown, iris, "{sparql}");
        }
    }
    // As CSV, the distance comes last; a search in another order has none.
    let model = json!({ "class": "Signal", "show": ["kind"], "area": around,
        "sort": { "distance": "area" } });
    let csv = |model: &Value| {
        let m = model.to_string();
        let url = format!("{base}/net/search/results");
        get(&url, &[("m", &m), ("f", "csv"), ("limit", "1")]).2
    };
    let text = csv(&model);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "iri,label,kind,distance (m)");
    assert!(
        lines[1].ends_with(",0") || lines[1].ends_with(",0.0"),
        "{text}"
    );
    let by_label = json!({ "class": "Signal", "show": ["kind"], "area": around });
    assert_eq!(csv(&by_label).lines().next(), Some("iri,label,kind"));
    assert!(
        find(&base, &by_label, None).1["rows"][0]
            .get("distance")
            .is_none()
    );
    // A side the search does not have, and other mistakes.
    for (sort, reason) in [
        (json!({ "distance": "area" }), "no area"),
        (json!({ "distance": "near" }), "no near"),
        (json!({ "distance": "Mechelen" }), "\"area\" or \"near\""),
        (json!({ "distance": "area", "key": "kind" }), "not both"),
        (json!({ "desc": true }), "no key"),
    ] {
        let model = json!({ "class": "Signal", "sort": sort });
        let (status, _, body) = find(&base, &model, None);
        assert_eq!(status, 422, "{model}: {body}");
        assert!(body.contains(reason), "{model}: {body}");
    }
}

/// Places of every kind of geometry: two lines of about 1 and 5 km in Belgium's Lambert 72, one
/// of about 111 km in degrees, a square of 1 km² in Lambert 72, points, one resource with a
/// point and a line, and two without a geometry.
fn places_to_measure() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         ex:none1 a ex:Place ; rdfs:label \"none1\" ; ex:colour \"red\" .\n\
         ex:none2 a ex:Place ; rdfs:label \"none2\" ; ex:colour \"blue\" .\n\
         ex:rail a ex:Operator ; rdfs:label \"Rail\" .\n",
    );
    let lambert = "<http://www.opengis.net/def/crs/EPSG/0/31370> ";
    for (name, colour, geometries) in [
        ("p1", "red", vec!["POINT(4.4 50.8)".to_owned()]),
        ("p2", "blue", vec!["POINT(4.5 50.9)".to_owned()]),
        (
            "km1",
            "red",
            vec![format!("{lambert}LINESTRING(150000 170000, 150000 171000)")],
        ),
        (
            "km5",
            "blue",
            vec![format!(
                "{lambert}MULTILINESTRING((150000 170000, 150000 172000), (151000 170000, 151000 173000))"
            )],
        ),
        ("km111", "red", vec!["LINESTRING(4 50, 4 51)".to_owned()]),
        (
            "square",
            "red",
            vec![format!(
                "{lambert}POLYGON((150000 170000, 151000 170000, 151000 171000, 150000 171000, 150000 170000))"
            )],
        ),
        (
            "both",
            "blue",
            vec![
                "POINT(4.4 50.8)".to_owned(),
                format!("{lambert}LINESTRING(150000 170000, 150000 171000)"),
            ],
        ),
    ] {
        let geometries: Vec<String> = geometries
            .iter()
            .map(|w| format!("[ geo:asWKT \"{w}\"^^geo:wktLiteral ]"))
            .collect();
        ttl.push_str(&format!(
            "ex:{name} a ex:Place ; rdfs:label \"{name}\" ; ex:colour \"{colour}\" ; \
             geo:hasGeometry {} .\n",
            geometries.join(", ")
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// #1680: a geometry's type, and whether there is one, are conditions and have counts.
#[test]
fn a_search_filters_on_the_type_of_the_geometry() {
    let base = places_to_measure();
    let of = |conditions: Value| {
        let (status, found, body) =
            find(&base, &json!({"class": "Place", "where": conditions}), None);
        assert_eq!(status, 200, "{body}");
        assert_eq!(found["count"], names(&found).len(), "{body}");
        names(&found)
    };
    let is = |kind: &str| json!({"key": "@geometry", "op": "is", "value": kind});
    assert_eq!(of(json!([is("Point")])), ["both", "p1", "p2"]);
    // A resource with two geometries is found by the type of each.
    assert_eq!(of(json!([is("LineString")])), ["both", "km1", "km111"]);
    let none = json!({"key": "@geometry", "op": "missing"});
    assert_eq!(of(json!([none])), ["none1", "none2"]);
    let some = json!({"key": "@geometry", "op": "exists"});
    assert_eq!(of(json!([some])).len(), 7);
    // Several types, or none, as the facet's ticks ask it; and beside another condition.
    let any = json!({"any": [is("Polygon"), none]});
    assert_eq!(of(json!([any])), ["none1", "none2", "square"]);
    let red = json!({"key": "colour", "op": "is", "value": "red"});
    assert_eq!(of(json!([any, red])), ["none1", "square"]);

    let types = |model: Value| pairs(&suggest(&base, &model, &[("key", "@geometry")]));
    let expected = |v: &[(&str, u64)]| -> Vec<(String, u64)> {
        v.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect()
    };
    let all = types(json!({"class": "Place"}));
    assert_eq!(
        all,
        expected(&[
            ("LineString", 3),
            ("Point", 3),
            ("MultiLineString", 1),
            ("Polygon", 1)
        ])
    );
    // Each count is what the condition finds.
    for (kind, n) in &all {
        assert_eq!(of(json!([is(kind)])).len() as u64, *n, "{kind}");
    }
    assert_eq!(
        types(json!({"class": "Place", "where": [red]})),
        expected(&[("LineString", 2), ("Point", 1), ("Polygon", 1)])
    );
    // Beside an area, which the point and the lines in Brussels meet.
    let brussels =
        json!({"class": "Place", "area": [4.39, 50.79, 4.41, 50.81], "where": [is("Point")]});
    let (_, found, _) = find(&base, &brussels, None);
    assert_eq!(names(&found), ["both", "p1"]);
}

/// #1680: lines have a length and polygons an area, in metres whatever the data's CRS.
#[test]
fn a_search_filters_on_length_and_area_in_metres() {
    let base = places_to_measure();
    let of = |key: &str, op: &str, value: &str| {
        let model = json!({"class": "Place", "where": [{"key": key, "op": op, "value": value}]});
        let (status, found, body) = find(&base, &model, None);
        assert_eq!(status, 200, "{body}");
        names(&found)
    };
    assert_eq!(of("@length", "between", "990..1010"), ["both", "km1"]);
    assert_eq!(of("@length", "between", "4990..5010"), ["km5"]);
    assert_eq!(of("@length", "gt", "100000"), ["km111"]);
    assert_eq!(of("@area", "between", "990000..1010000"), ["square"]);
    // A polygon has no length and a line no area.
    assert_eq!(of("@length", "ge", "0"), ["both", "km1", "km111", "km5"]);
    assert_eq!(of("@area", "ge", "0"), ["square"]);
    assert_eq!(of("@length", "missing", "").len(), 5);

    let model = json!({"class": "Place"});
    let answer = suggest(&base, &model, &[("key", "@length"), ("buckets", "4")]);
    assert_eq!(answer["unit"], "m");
    assert_eq!(answer["kind"], "number");
    assert_eq!(answer["total"], 4);
    let buckets = answer["buckets"].as_array().unwrap();
    let counts: Vec<u64> = buckets
        .iter()
        .map(|b| b["count"].as_u64().unwrap())
        .collect();
    assert_eq!(counts, [3, 0, 0, 1]);
    // The first bucket's bounds, as the facet sets them, find what it counts.
    let range = format!("{}..{}", buckets[0]["from"], buckets[0]["to"]);
    assert_eq!(of("@length", "between", &range).len(), 3);
    let answer = suggest(&base, &model, &[("key", "@area"), ("buckets", "4")]);
    assert_eq!(
        (&answer["unit"], &answer["total"]),
        (&json!("m2"), &json!(1))
    );
    // Narrowed to points, nothing is left to measure.
    let points = json!({"class": "Place", "where": [{"key": "colour", "op": "is", "value": "blue"},
        {"key": "@geometry", "op": "is", "value": "Polygon"}]});
    let answer = suggest(&base, &points, &[("key", "@length"), ("buckets", "4")]);
    assert_eq!(answer["total"], 0);
}

#[test]
fn a_class_without_a_geometry_has_no_geometry_facets() {
    let base = places_to_measure();
    for key in ["@geometry", "@length", "@area"] {
        let model = json!({"class": "Operator", "where": [{"key": key, "op": "exists"}]});
        let (status, _, body) = find(&base, &model, None);
        assert_eq!(status, 422, "{body}");
        assert!(body.contains("has no geometry"), "{body}");
    }
    let wrong = json!({"class": "Place", "where": [{"key": "@volume", "op": "exists"}]});
    assert_eq!(find(&base, &wrong, None).0, 422);
}

/// The keys of a class as `key kind target`, those marked as inferred apart.
fn keys_of(base: &str, class: &str) -> (Vec<String>, Vec<String>) {
    let answer = ureq::get(&format!("{base}/net/search/classes"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    let answer: Value = serde_json::from_str(&answer).unwrap();
    let class = answer["classes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == class)
        .unwrap();
    let (mut said, mut inferred) = (Vec::new(), Vec::new());
    for p in class["properties"].as_array().unwrap() {
        let key = format!(
            "{} {} {}",
            p["key"].as_str().unwrap(),
            p["kind"].as_str().unwrap(),
            p["target"].as_str().unwrap_or("-")
        );
        if p["inferred"] == true {
            inferred.push(key);
        } else {
            said.push(key);
        }
    }
    said.sort();
    inferred.sort();
    (said, inferred)
}

/// Under a kept entailment a class has the keys its data has without one, links included, and
/// what is inferred of its own records, marked: none of its sibling classes (#1773).
#[test]
fn a_kept_entailment_leaves_the_keys_of_a_class_as_they_are() {
    use tripletrail::oxigraph::model::NamedNode;
    use tripletrail::store::entail::Regime;
    let ttl = "@prefix ex: <http://example.com/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
ex:Asset a owl:Class . ex:Person a owl:Class .
ex:Bridge a owl:Class ; rdfs:subClassOf ex:Asset .
ex:Signal a owl:Class ; rdfs:subClassOf ex:Asset .
ex:title a owl:DatatypeProperty ; rdfs:subPropertyOf rdfs:label ; rdfs:domain ex:Asset .
ex:maker a owl:ObjectProperty ; rdfs:domain ex:Asset ; rdfs:range ex:Person .
ex:architect a owl:ObjectProperty ; rdfs:subPropertyOf ex:maker ; rdfs:domain ex:Bridge ; rdfs:range ex:Person .
ex:operator a owl:ObjectProperty ; rdfs:domain ex:Signal ; rdfs:range ex:Person .
ex:familyName a owl:DatatypeProperty ; rdfs:domain ex:Person .
ex:anna a ex:Person ; rdfs:label \"Anna Peeters\" ; ex:familyName \"Peeters\" .
ex:b1 a ex:Bridge ; ex:title \"North bridge\" ; ex:architect ex:anna .
ex:b2 a ex:Bridge ; ex:title \"South bridge\" ; ex:architect ex:anna .
ex:s1 a ex:Signal ; ex:title \"Signal 1\" ; ex:operator ex:anna .
";
    let base = |regime: Option<Regime>| {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        if let Some(regime) = regime {
            let graph = NamedNode::new("urn:tripletrail:inferred").unwrap();
            engine.set_entailment(Some(graph), regime).unwrap();
            engine.set_union_default_graph(true);
        }
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("net".to_owned(), engine)],
            Options::default(),
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        base
    };
    let plain = base(None);
    let (bridge, none) = keys_of(&plain, "Bridge");
    assert_eq!(bridge, ["architect reference Person", "title text -"]);
    assert_eq!(none, [""; 0]);
    let (signal, _) = keys_of(&plain, "Signal");
    let (person, _) = keys_of(&plain, "Person");
    for regime in [Regime::Rdfs, Regime::OwlRl] {
        let kept = base(Some(regime));
        let (said, inferred) = keys_of(&kept, "Bridge");
        assert_eq!(said, bridge, "{regime:?}");
        assert_eq!(inferred, ["label text -", "maker reference Person"]);
        let (said, inferred) = keys_of(&kept, "Signal");
        assert_eq!(said, signal, "{regime:?}");
        assert_eq!(inferred, ["label text -"]);
        let (said, inferred) = keys_of(&kept, "Person");
        assert_eq!(said, person, "{regime:?}");
        assert_eq!(inferred, [""; 0]);
        // The link shows the person's name.
        let model = json!({ "class": "Bridge", "where": [], "show": ["architect"] });
        let (status, answer, _) = find(&kept, &model, None);
        assert_eq!(status, 200);
        assert!(answer.to_string().contains("Anna Peeters"), "{answer}");
    }
}

/// #1790: a range on one property is two conditions and one column, in the JSON and the CSV.
#[test]
fn two_conditions_on_a_property_show_it_once() {
    let base = network();
    let m = json!({ "class": "Section", "show": ["maxSpeed"], "where": [
        { "key": "maxSpeed", "op": "ge", "value": "1" },
        { "key": "maxSpeed", "op": "le", "value": "1000" } ] });
    let (status, found, body) = find(&base, &m, None);
    assert_eq!(status, 200, "{body}");
    let keys: Vec<&str> = found["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["maxSpeed"], "{body}");
    let row = &found["rows"][0];
    assert!(row["values"]["maxSpeed"].is_number(), "{row}");
    let csv = ureq::get(&format!("{base}/net/search/results"))
        .query("m", &m.to_string())
        .query("f", "csv")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert_eq!(csv.lines().next(), Some("iri,label,maxSpeed"), "{csv}");
}

/// #2208: a link to records of several classes stays a link when it leads to the geometry, and its
/// values are named; the property that holds the geometry is still the geometry.
#[test]
fn a_link_to_several_classes_that_leads_to_the_geometry_is_a_link() {
    const DATA: &str = "@prefix ex: <http://example.org/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
        ex:P1 a ex:Pump ; rdfs:label \"Pump 1\" ; ex:hasLocation ex:R1 .
        ex:B1 a ex:Boiler ; rdfs:label \"Boiler 1\" ; ex:hasLocation ex:R1 .
        ex:W1 a ex:WorkOrder ; rdfs:label \"Job 1\" ; ex:onEquipment ex:P1 .
        ex:W2 a ex:WorkOrder ; rdfs:label \"Job 2\" ; ex:onEquipment ex:B1 .
        ex:R1 a ex:Room ; rdfs:label \"Room 1\" ";
    let node = "[ a geo:Geometry ; geo:asWKT \"POINT(4.4 50.9)\"^^geo:wktLiteral ] .";
    for (geometry, room) in [
        (format!("; geo:hasGeometry {node}"), Some("hasGeometry")),
        // A node under a property of the data's own, and none at all.
        (format!("; ex:place {node}"), None),
        (".".to_owned(), None),
    ] {
        let engine = Engine::new_tripletrail();
        engine
            .load(RdfFormat::Turtle, format!("{DATA}{geometry}").as_bytes())
            .unwrap();
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("ds".to_owned(), engine)],
            Options::default(),
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        let ask = |path: &str, params: &[(&str, &str)]| -> Value {
            let mut r = ureq::get(&format!("{base}/ds/search/{path}"));
            for (k, v) in params {
                r = r.query(k, v);
            }
            serde_json::from_str(&r.call().unwrap().into_string().unwrap()).unwrap()
        };
        let classes = ask("classes", &[]);
        let class = |id: &str| -> Value {
            let all = classes["classes"].as_array().unwrap();
            all.iter().find(|c| c["id"] == id).unwrap().clone()
        };
        let kind = |class: &Value, key: &str| -> Value {
            let all = class["properties"].as_array().unwrap();
            let p = all.iter().find(|p| p["key"] == key);
            p.unwrap_or_else(|| panic!("{key} in {class}"))["kind"].clone()
        };
        let order = class("WorkOrder");
        assert_eq!(kind(&order, "onEquipment"), "iri", "{geometry}");
        if let Some(key) = room {
            // The orders are still drawn, in their room.
            assert_eq!(order["geometry"], true, "{order}");
            assert_eq!(kind(&class("Room"), key), "geometry");
        }
        let model = json!({ "class": "WorkOrder", "show": ["onEquipment"],
            "where": [{ "key": "onEquipment", "op": "contains", "value": "pump" }] });
        let found = ask("results", &[("m", &model.to_string())]);
        assert_eq!(found["rows"].as_array().unwrap().len(), 1, "{found}");
        assert!(
            found.to_string().contains("\"label\":\"Pump 1\""),
            "{found}"
        );
        let model = json!({ "class": "WorkOrder" });
        let values = ask(
            "values",
            &[("m", &model.to_string()), ("key", "onEquipment")],
        );
        let mut labels: Vec<&str> = values["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["label"].as_str().unwrap())
            .collect();
        labels.sort_unstable();
        assert_eq!(labels, ["Boiler 1", "Pump 1"], "{values}");
    }
}

/// #2214, #2215: dates compare and sort by when they are, whatever UTC offset each is written
/// with, and a day is its whole span: `before` and `after` leave it out, `from` and `until` take
/// it in.
#[test]
fn dates_compare_by_when_they_are() {
    let ttl = r#"@prefix ex: <http://example.org/> . @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
        ex:a a ex:Call ; ex:eta "2026-12-26T20:00:00-05:00"^^xsd:dateTime ; ex:day "2026-12-26"^^xsd:date .
        ex:b a ex:Call ; ex:eta "2026-12-27T00:30:00Z"^^xsd:dateTime ; ex:day "2026-12-27"^^xsd:date .
        ex:c a ex:Call ; ex:eta "2026-12-27T00:30:00+01:00"^^xsd:dateTime ; ex:day "2026-12-28"^^xsd:date .
        ex:d a ex:Call ; ex:eta "2026-12-27T23:59:59.5"^^xsd:dateTime ; ex:day "2027-01-01"^^xsd:date .
        ex:e a ex:Call ; ex:eta "soon"^^xsd:dateTime .
        "#;
    let engine = || {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        engine
    };
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("utc".to_owned(), engine()), ("local".to_owned(), engine())],
        Options {
            time_offsets: vec![("local".to_owned(), 60)],
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let rows = |ds: &str, m: Value| -> String {
        let answer = ureq::get(&format!("{base}/{ds}/search/results"))
            .query("m", &m.to_string())
            .call()
            .unwrap()
            .into_string()
            .unwrap();
        let answer: Value = serde_json::from_str(&answer).unwrap();
        answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["iri"].as_str().unwrap().rsplit('/').next().unwrap())
            .collect()
    };
    let of = |ds: &str, key: &str, op: &str, value: &str| {
        rows(
            ds,
            json!({ "class": "Call", "where": [{ "key": key, "op": op, "value": value }] }),
        )
    };
    for (op, value, found) in [
        ("before", "2026-12-27T00:00:00Z", "c"),
        ("after", "2026-12-27T00:00:00Z", "abde"),
        ("before", "2026-12-27T00:30:00Z", "c"),
        ("until", "2026-12-27T00:30:00Z", "bc"),
        ("after", "2026-12-27T00:30:00Z", "ade"),
        ("from", "2026-12-27T00:30:00Z", "abde"),
        // A day: from its start, until its end.
        ("before", "2026-12-27", "c"),
        ("after", "2026-12-26", "abde"),
        ("after", "2026-12-27", "e"),
        ("from", "2026-12-27", "abde"),
        ("until", "2026-12-26", "c"),
        ("until", "2026-12-27", "abcd"),
        ("on", "2026-12-26", "c"),
        ("on", "2026-12-27", "abd"),
        ("on", "2026-12", "abcd"),
        ("on", "2026", "abcd"),
        // A time to the hour, minute or second, with or without an offset.
        ("on", "2026-12-27T01", "a"),
        ("on", "2026-12-27 00:30", "b"),
        ("on", "2026-12-27T00:30+01:00", "c"),
        ("on", "2026-12-27T00:30+0100", "c"),
        ("on", "2026-12-27T23:59:59", "d"),
        ("from", "2026-12-27T00:30", "abde"),
        ("until", "2026-12-27T00:30", "bc"),
        // A value that is no date is compared as text.
        ("on", "soon", "e"),
    ] {
        assert_eq!(of("utc", "eta", op, value), found, "{op} {value}");
    }
    for (op, found) in [
        ("before", "a"),
        ("after", "cd"),
        ("from", "bcd"),
        ("until", "ab"),
        ("on", "b"),
    ] {
        assert_eq!(of("utc", "day", op, "2026-12-27"), found, "{op}");
    }
    // At +01:00, the day starts an hour earlier: c is on it, and d is read there too.
    assert_eq!(of("local", "eta", "on", "2026-12-27"), "abcd");
    assert_eq!(of("local", "eta", "before", "2026-12-27"), "");
    assert_eq!(of("local", "eta", "before", "2026-12-27T00:30:00Z"), "c");
    // A pair of the same day, and the order.
    let pair = json!({ "class": "Call", "where": [
        { "key": "eta", "op": "from", "value": "2026-12-27" },
        { "key": "eta", "op": "until", "value": "2026-12-27" },
    ] });
    assert_eq!(rows("utc", pair), "abd");
    for (desc, order) in [(false, "cbad"), (true, "dabc")] {
        let m = json!({ "class": "Call", "show": ["eta"], "sort": { "key": "eta", "desc": desc } });
        assert_eq!(rows("utc", m).replace('e', ""), order);
    }
}

/// #2266: durations and clock times compare and sort by value, as in SPARQL.
#[test]
fn durations_and_clock_times_compare_by_value() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix ex: <http://example.org/> . @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            ex:a a ex:Dep ; ex:at "PT9H"^^xsd:dayTimeDuration ; ex:opens "07:30:00"^^xsd:time .
            ex:b a ex:Dep ; ex:at "PT10H"^^xsd:dayTimeDuration ; ex:opens "10:00:00"^^xsd:time .
            ex:c a ex:Dep ; ex:at "PT90M"^^xsd:dayTimeDuration ; ex:opens "09:15:00"^^xsd:time .
            ex:d a ex:Dep ; ex:at "PT25H10M"^^xsd:dayTimeDuration ; ex:opens "23:00:00"^^xsd:time .
            ex:e a ex:Dep ; ex:at "P1D"^^xsd:dayTimeDuration .
            "#
            .as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("net".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let names = |m: Value| -> String {
        let (code, answer, body) = find(&base, &m, None);
        assert_eq!(code, 200, "{m}: {body}");
        answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["iri"].as_str().unwrap().rsplit('/').next().unwrap())
            .collect()
    };
    for (key, desc, order) in [
        ("at", false, "cabed"),
        ("at", true, "debac"),
        ("opens", false, "acbde"),
    ] {
        let sort = json!({ "key": key, "desc": desc });
        assert_eq!(
            names(json!({ "class": "Dep", "show": [key], "sort": sort })),
            order
        );
    }
    for (key, op, value, found) in [
        ("at", "gt", "PT10H", "de"),
        ("at", "ge", "PT600M", "bde"),
        ("at", "lt", "PT9H", "c"),
        ("at", "eq", "PT24H", "e"),
        ("at", "between", "PT9H..P1D", "abe"),
        ("opens", "ge", "09:15", "bcd"),
        ("opens", "le", "09:15:00", "ac"),
        ("opens", "between", "07:30..10:00", "abc"),
    ] {
        let m = json!({ "class": "Dep", "where": [{ "key": key, "op": op, "value": value }] });
        assert_eq!(names(m), found, "{key} {op} {value}");
    }
    for (key, op, value, says) in [
        ("at", "gt", "10", "at needs a duration, such as PT1H30M"),
        (
            "opens",
            "lt",
            "soon",
            "opens needs a time of day, such as 07:30",
        ),
        ("opens", "between", "7..8", "two times, like 07:30..09:00"),
    ] {
        let m = json!({ "class": "Dep", "where": [{ "key": key, "op": op, "value": value }] });
        let (code, _, body) = find(&base, &m, None);
        assert_eq!(code, 422, "{body}");
        assert!(body.contains(says), "{body}");
    }
}
