//! The values of a range facet (#2582): `min`, `max`, `withValue` and the classes are those of its
//! numbers, whatever stands beside them, by the queries as by the facet index, and a filter from
//! `min` to `max` keeps the features that are counted.

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const PREFIXES: &str = "@prefix ex: <http://example.com/> .\n\
    @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
    @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
    @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
    @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n";

/// Per class: the values of its features (one feature each, `;` between two values of one), and
/// `min`, `max`, `withValue` and the counts of two classes.
const CASES: &[(&str, &[&str], Value4)] = &[
    ("Plain", &["1", "-3"], ("-3.0", "1.0", 2, &[1, 1])),
    ("Text", &["1", "-3", "\"txt\""], ("-3.0", "1.0", 2, &[1, 1])),
    (
        "Digits",
        &["1", "-3", "\"12\""],
        ("-3.0", "1.0", 2, &[1, 1]),
    ),
    (
        "Language",
        &["1", "-3", "\"12\"@en"],
        ("-3.0", "1.0", 2, &[1, 1]),
    ),
    (
        "Invalid",
        &["1", "-3", "\"a\"^^xsd:integer", "\"7.5\"^^xsd:integer"],
        ("-3.0", "1.0", 2, &[1, 1]),
    ),
    (
        "NoNumber",
        &["1", "-3", "\"NaN\"^^xsd:double"],
        ("-3.0", "1.0", 2, &[1, 1]),
    ),
    // The number counts, not what stands beside it on the same feature.
    (
        "Both",
        &[
            "1",
            "-3 ; \"NaN\"^^xsd:double ; \"z\"",
            "\"NaN\"^^xsd:float ; 0",
        ],
        ("-3.0", "1.0", 3, &[1, 2]),
    ),
    (
        "Beside",
        &["1", "-3", "\"2020-01-01\"^^xsd:date"],
        ("-3.0", "1.0", 2, &[1, 1]),
    ),
    (
        "Infinite",
        &["1", "-3", "\"INF\"^^xsd:double"],
        ("-3.0", "\"INF\"", 3, &[3]),
    ),
    (
        "Below",
        &["1", "-3", "\"-INF\"^^xsd:float"],
        ("\"-INF\"", "1.0", 3, &[3]),
    ),
    ("OnlyText", &["\"b\"", "\"a\""], ("null", "null", 0, &[0])),
    (
        "OnlyInvalid",
        &["\"b\"^^xsd:integer", "\"NaN\"^^xsd:double"],
        ("null", "null", 0, &[0]),
    ),
    // Dates have bounds, and no number.
    (
        "Dates",
        &[
            "\"2021-05-01\"^^xsd:date",
            "\"2020-01-01\"^^xsd:date",
            "\"9 May\"^^xsd:date",
            "\"unknown\"",
        ],
        ("\"2020-01-01\"", "\"2021-05-01\"", 0, &[0]),
    ),
    (
        "Times",
        &[
            "\"08:30:00\"^^xsd:time",
            "\"12:00:00Z\"^^xsd:time",
            "\"noon\"^^xsd:time",
        ],
        ("\"08:30:00\"", "\"12:00:00Z\"", 0, &[0]),
    ),
    (
        "Years",
        &["\"2004\"^^xsd:gYear", "\"1987\"^^xsd:gYear"],
        ("1987.0", "2004.0", 0, &[0, 0]),
    ),
];

type Value4 = (&'static str, &'static str, u64, &'static [u64]);

fn get(url: &str) -> Value {
    let answer = match ureq::get(url).call() {
        Ok(r) => r.into_string().unwrap(),
        Err(ureq::Error::Status(status, r)) => {
            panic!("{url}: {status} {}", r.into_string().unwrap())
        }
        Err(e) => panic!("{url}: {e}"),
    };
    serde_json::from_str(&answer).unwrap()
}

#[test]
fn the_bounds_and_classes_are_those_of_the_numbers() {
    let mut data = PREFIXES.to_owned();
    let mut shapes = PREFIXES.to_owned();
    for (class, features, _) in CASES {
        for (i, values) in features.iter().enumerate() {
            data += &format!(
                "ex:{class}{i} a ex:{class} ; geo:hasGeometry [ geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral ] .\n"
            );
            for value in values.split(" ; ") {
                data += &format!("ex:{class}{i} ex:v {value} .\n");
            }
        }
        shapes += &format!(
            "<urn:my:{class}> a sh:NodeShape ; sh:targetClass ex:{class} ; tts:key \"{class}\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property [ sh:path ex:v ; tts:key \"v\" ; tts:facet tts:Facet-Range ] .\n"
        );
    }
    let dir = tripletrail_testdir::tempdir("facet-range-values");
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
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
    let root = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    ureq::put(&format!("{root}/$/datasets/kg/shapes/files/mine.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(&shapes)
        .unwrap();
    let facets = |class: &str, query: &str| {
        get(&format!(
            "{root}/kg/tiles/facets/{class}?bbox=-1,0,10,2&{query}"
        ))
    };
    for counted in ["queries", "index"] {
        for (class, features, (min, max, with_value, classes)) in CASES {
            let answer = facets(class, "bins=2");
            let facet = &answer["facets"][0];
            let counts: Vec<&Value> = facet["classes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| &c["count"])
                .collect();
            let json = |text: &str| serde_json::from_str::<Value>(text).unwrap();
            assert_eq!(
                json!([facet["min"], facet["max"], facet["withValue"], counts]),
                json!([json(min), json(max), with_value, classes]),
                "{class}, {counted}: {facet}"
            );
            assert_eq!(facet["count"], features.len(), "{class}, {counted}");
            // From the lowest to the highest: the features with a value.
            if *with_value == 0 {
                continue;
            }
            let end = |end: &str| match &facet[end] {
                Value::String(text) => text.clone(),
                n => n.to_string(),
            };
            for filter in [
                format!("v.min={}&v.max={}", end("min"), end("max")),
                format!("v.min={}", end("min")),
                format!("v.max={}", end("max")),
            ] {
                let kept = facets(class, &filter);
                assert_eq!(
                    kept["features"], *with_value,
                    "{class}, {counted}, {filter}"
                );
            }
        }
        if counted == "queries" {
            let done = handle.warm_map("kg").unwrap();
            assert!(!done.contains("failed"), "{done}");
        }
    }
    // Of several collections: infinity is above every number.
    let all = get(&format!(
        "{root}/kg/tiles/facets?collection=Plain&collection=Infinite&collection=Text"
    ));
    let shared = &all["shared"][0];
    assert_eq!(
        (&shared["min"], &shared["max"], &shared["withValue"]),
        (&json!(-3.0), &json!("INF"), &json!(7)),
        "{all}"
    );
}
