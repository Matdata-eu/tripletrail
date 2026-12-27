//! `measure=sum:{key}` on the facets (#2163): the numbers of a range facet added up per value,
//! checked against SPARQL.

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Handle, Options, Server};

const PREFIXES: &str = "@prefix ex: <http://example.com/> .\n\
    @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
    @prefix qudt: <http://qudt.org/schema/qudt/> .\n\
    @prefix unit: <http://qudt.org/vocab/unit/> .\n\
    @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
    @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
    @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n";

/// A section with a line of its own length, and `rest`.
fn section(class: &str, name: &str, i: usize, rest: &str) -> String {
    let (x, y) = (4.3 + i as f64 * 0.01, 50.8 + i as f64 * 0.003);
    format!(
        "ex:{name} a ex:{class} ; {rest} geo:hasGeometry [ geo:asWKT \
         \"LINESTRING(4.3 50.8, {x} {y}, {x} 50.9)\"^^geo:wktLiteral ] .\n"
    )
}

/// A shape of `class` with its values facet and, with a `unit`, the declared length to add up.
fn shape(class: &str, unit: Option<&str>) -> String {
    let declared = unit.map_or_else(String::new, |unit| {
        format!(
            " , [ sh:path ex:declared ; tts:key \"declared\" ; tts:facet tts:Facet-Range ; qudt:hasUnit unit:{unit} ] ,\n\
               [ sh:path ex:tracks ; tts:key \"tracks\" ; tts:facet tts:Facet-Range ] ,\n\
               [ sh:path ex:opened ; tts:key \"opened\" ; sh:datatype xsd:date ; tts:facet tts:Facet-Range ]"
        )
    });
    format!(
        "ex:{class}Shape a sh:NodeShape ; sh:targetClass ex:{class} ; tts:key \"{class}\" ;\n\
           tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
           sh:property [ sh:path ex:status ; tts:key \"status\" ; tts:facet tts:Facet-Values ]{declared} .\n"
    )
}

struct Served {
    root: String,
    handle: Handle,
    engine: Engine,
    /// Holds the shapes: removed once it is dropped.
    _dir: tripletrail_testdir::TestDir,
}

impl Served {
    fn new() -> Self {
        let sections = [
            "ex:status ex:A ; ex:declared 0.1 ; ex:tracks 2 ;",
            "ex:status ex:A ; ex:declared 0.2 ; ex:tracks 1 ;",
            "ex:status ex:A , ex:B ; ex:declared 5 , 7.5 ; ex:tracks 2 ;",
            "ex:status ex:B ; ex:declared 0 ; ex:opened \"2020-01-01\"^^xsd:date ;",
            "ex:status ex:B ;",
            "ex:declared \"unknown\" ;",
            "ex:status ex:A ; ex:declared \"INF\"^^xsd:double ;",
            "ex:declared 3 ;",
            "ex:status ex:B , ex:A ; ex:declared 0.0 , -2 ;",
            "ex:status ex:B ; ex:declared \"INF\"^^xsd:double , 2 ;",
        ];
        let mut ttl = PREFIXES.to_owned();
        for (i, rest) in sections.iter().enumerate() {
            ttl += &section("Section", &format!("s{i}"), i, rest);
        }
        for (class, name, i, rest) in [
            ("Siding", "d0", 3, "ex:status ex:A ; ex:declared 0.3 ;"),
            ("Siding", "d1", 4, "ex:status ex:C ;"),
            ("Siding", "d2", 5, "ex:status ex:C ;"),
            ("Yard", "y0", 5, "ex:status ex:A ; ex:declared 400 ;"),
            ("Yard", "y1", 6, "ex:status ex:A ;"),
            ("Yard", "y2", 7, "ex:status ex:B ;"),
            ("Post", "p0", 6, "ex:status ex:A ;"),
            ("Post", "p1", 7, "ex:status ex:A ;"),
            ("Post", "p2", 8, "ex:status ex:B ;"),
        ] {
            ttl += &section(class, name, i, rest);
        }
        // Outside CRS84: no facet index.
        for (i, status) in ["A", "A", "B"].iter().enumerate() {
            ttl += &format!(
                "ex:f{i} a ex:Far ; ex:status ex:{status} ; ex:declared 9 ; geo:hasGeometry [ geo:asWKT \
                 \"<http://www.opengis.net/def/crs/EPSG/0/31370> LINESTRING(149000 170000, 149500 170000)\"^^geo:wktLiteral ] .\n"
            );
        }
        let dir = tripletrail_testdir::tempdir("facet-sums");
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine.clone())],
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
        let shapes = [
            PREFIXES.to_owned(),
            shape("Section", Some("KiloM")),
            shape("Siding", Some("KiloM")),
            shape("Yard", Some("M")),
            shape("Far", Some("KiloM")),
            shape("Post", None),
        ]
        .concat();
        ureq::put(&format!("{root}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(&shapes)
            .unwrap();
        handle.warm_map("kg").unwrap();
        Self {
            root,
            handle,
            engine,
            _dir: dir,
        }
    }

    fn facets(&self, path: &str) -> Value {
        let url = format!("{}/kg/tiles/facets{path}", self.root);
        let text = ureq::get(&url).call().unwrap().into_string().unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn refused(&self, path: &str) -> String {
        match ureq::get(&format!("{}/kg/tiles/facets{path}", self.root)).call() {
            Err(ureq::Error::Status(400, r)) => r.into_string().unwrap(),
            other => panic!("{path}: {other:?}"),
        }
    }

    /// The highest finite number of `property` of each section that `pattern` keeps, by SPARQL.
    fn highest(&self, property: &str, pattern: &str) -> HashMap<String, Option<f64>> {
        let query = format!(
            "PREFIX ex: <http://example.com/> SELECT ?f (MAX(?n) AS ?h) WHERE {{ \
               {{ SELECT DISTINCT ?f WHERE {{ ?f a ex:Section . {pattern} }} }} \
               OPTIONAL {{ ?f ex:{property} ?n FILTER(isNumeric(?n) && ABS(?n) < 1e300) }} }} GROUP BY ?f"
        );
        let csv = ureq::get(&format!("{}/kg/sparql", self.root))
            .query("query", &query)
            .set("Accept", "text/csv")
            .call()
            .unwrap()
            .into_string()
            .unwrap();
        csv.lines()
            .skip(1)
            .map(|row| {
                let (f, n) = row.trim_end().rsplit_once(',').unwrap();
                (f.to_owned(), n.parse().ok())
            })
            .collect()
    }
}

/// Compares one group's `sums.{key}` and count with the numbers SPARQL gives for its features.
fn same(group: &Value, key: &str, numbers: &HashMap<String, Option<f64>>, what: &str) {
    let sum = &group["sums"][key];
    let expected: f64 = numbers.values().flatten().sum();
    let got = sum["sum"]
        .as_f64()
        .unwrap_or_else(|| panic!("{what}: {group}"));
    assert!(
        (got - expected).abs() < 1e-9,
        "{what}: {got} for {expected}"
    );
    let none = numbers.values().filter(|n| n.is_none()).count();
    let zero = numbers.values().filter(|n| **n == Some(0.0)).count();
    assert_eq!(sum["none"]["count"], none, "{what}: {group}");
    assert_eq!(sum["zero"]["count"], zero, "{what}: {group}");
}

fn facet<'a>(answer: &'a Value, key: &str) -> &'a Value {
    let facets = answer["facets"].as_array().unwrap();
    facets.iter().find(|f| f["key"] == key).unwrap()
}

#[test]
fn the_sums_are_those_of_sparql() {
    let served = Served::new();
    let answer = served
        .facets("/Section?measure=sum:declared,sum:tracks,length&missing=true&combinations=true");
    let status = facet(&answer, "status");
    for key in ["declared", "tracks"] {
        same(&answer, key, &served.highest(key, ""), "all");
        let without = served.highest(key, "FILTER NOT EXISTS { ?f ex:status ?s }");
        assert_eq!(without.len(), 2);
        same(&status["missing"], key, &without, "missing");
        for v in status["values"].as_array().unwrap() {
            let iri = v["value"].as_str().unwrap();
            let of = served.highest(key, &format!("?f ex:status <{iri}>"));
            assert_eq!(v["count"], of.len());
            same(v, key, &of, iri);
        }
        for c in status["combinations"].as_array().unwrap() {
            let mut pattern = String::new();
            let values: Vec<&str> = c["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["value"].as_str().unwrap())
                .collect();
            for v in &values {
                pattern += &format!("?f ex:status <{v}> . ");
            }
            pattern += &format!(
                "FILTER NOT EXISTS {{ ?f ex:status ?s FILTER(?s NOT IN (<{}>)) }}",
                values.join(">, <")
            );
            same(c, key, &served.highest(key, &pattern), &pattern);
        }
        // The sections without a year of opening, a range facet: its `missing` alone.
        let without = served.highest(key, "FILTER NOT EXISTS { ?f ex:opened ?s }");
        same(
            &facet(&answer, "opened")["missing"],
            key,
            &without,
            "opened",
        );
    }
    // 0.1 + 0.2 + 7.5 is written as it is read.
    let a = &status["values"][0];
    assert_eq!(
        (&a["value"], &a["sums"]["declared"]["sum"]),
        (&json!("http://example.com/A"), &json!(7.8))
    );

    // The drawn length of the features without a number, or with 0, and of the others.
    let declared = &answer["sums"]["declared"];
    let others = served.facets("/Section?measure=length&declared.min=0.05");
    let km = |v: &Value| v["km"].as_f64().unwrap();
    // INF is above 0.05 too, and is among those without a finite number.
    let infinite = served.facets("/Section?measure=length&declared.min=1e300");
    assert_eq!(infinite["features"], 2);
    let inf_only =
        served.facets("/Section?measure=length&status=http://example.com/A&declared.min=1e300");
    let sum = km(&declared["none"]) + km(&declared["zero"]) + km(&others) - km(&inf_only);
    assert!((sum - km(&answer)).abs() < 0.005, "{answer}");

    // Under a filter, the facet's own left out of its counts, as the counts are.
    let filtered = served.facets("/Section?measure=sum:declared&status=http://example.com/B");
    let of = served.highest("declared", "?f ex:status ex:B");
    same(&filtered, "declared", &of, "filtered");
    for v in facet(&filtered, "status")["values"].as_array().unwrap() {
        let iri = v["value"].as_str().unwrap();
        same(
            v,
            "declared",
            &served.highest("declared", &format!("?f ex:status <{iri}>")),
            iri,
        );
    }
    // Without `length`, no kilometres.
    assert!(filtered.get("km").is_none());
    assert_eq!(filtered["sums"]["declared"]["none"], json!({ "count": 1 }));

    // One sum is not answered for another, nor for the answer without.
    let one = served.facets("/Section?measure=sum:tracks");
    let keys: HashSet<&String> = one["sums"].as_object().unwrap().keys().collect();
    assert_eq!(keys, HashSet::from([&"tracks".to_owned()]));
    let two = served.facets("/Section?measure=sum:declared");
    assert!(two["sums"].get("tracks").is_none());
    assert!(served.facets("/Section").get("sums").is_none());
}

#[test]
fn collections_share_the_sums_of_those_that_have_the_facet() {
    let served = Served::new();
    let shared = |answer: &Value| {
        let shared = answer["shared"].as_array().unwrap();
        shared
            .iter()
            .find(|f| f["key"] == "status")
            .unwrap()
            .clone()
    };
    // Two with the facet and one without it, which has no sums.
    let answer = served.facets(
        "?collection=Section&collection=Siding&collection=Post&measure=length,sum:declared&missing=true&combinations=true",
    );
    let [section, siding, post] = [0, 1, 2].map(|i| &answer["collections"][i]);
    assert!(post.get("sums").is_none(), "{post}");
    let sum = |v: &Value| v["sums"]["declared"]["sum"].as_f64().unwrap();
    assert_eq!(sum(&answer), 13.1);
    assert_eq!((sum(section), sum(siding)), (12.8, 0.3));
    let none = &answer["sums"]["declared"]["none"];
    assert_eq!(none["count"], 5);
    assert!(none["km"].as_f64().unwrap() > 0.0);
    let status = shared(&answer);
    let a = &status["values"][0];
    assert_eq!((&a["value"], sum(a)), (&json!("http://example.com/A"), 8.1));
    assert_eq!(a["count"], 8);
    assert_eq!(sum(&status["missing"]), 3.0);
    let c = status["combinations"].as_array().unwrap();
    let only_a = c
        .iter()
        .find(|c| c["values"].as_array().unwrap().len() == 1)
        .unwrap();
    assert_eq!(sum(only_a), 0.6);

    // Another unit: not added up together, but each on its own.
    let answer =
        served.facets("?collection=Section&collection=Yard&measure=sum:declared,sum:tracks");
    assert!(answer["sums"]["declared"].is_null());
    assert_eq!(answer["sums"]["tracks"]["sum"], 5.0);
    assert_eq!(answer["collections"][1]["sums"]["declared"]["sum"], 400.0);
    assert!(shared(&answer)["values"][0]["sums"]["declared"].is_null());

    // Without a facet index: unknown, also together.
    let far = served.facets("/Far?measure=sum:declared&missing=true");
    let unknown = json!({ "declared": null });
    assert_eq!(far["sums"], unknown);
    assert_eq!(facet(&far, "status")["values"][0]["sums"], unknown);
    assert_eq!(
        facet(&far, "status")["missing"],
        json!({ "count": 0, "sums": unknown })
    );
    let answer = served.facets("?collection=Section&collection=Far&measure=sum:declared");
    assert_eq!(answer["sums"], unknown);

    // A key that is no number facet of a collection asked for.
    let known = "these are: declared, tracks";
    for (path, says) in [
        ("/Section?measure=sum:nothing", known),
        ("/Section?measure=length,sum:opened", known),
        ("/Section?measure=sum:status", known),
        ("/Section?measure=sum:", known),
        ("/Post?measure=sum:declared", "no range facet of numbers"),
        (
            "?collection=Post&measure=sum:declared",
            "no range facet of numbers",
        ),
        ("/Section?measure=area", "area is none of length, sum:KEY"),
    ] {
        let body = served.refused(path);
        assert!(body.contains(says), "{path}: {body}");
    }
}

#[test]
fn after_a_write_the_sums_are_those_of_the_index_that_answers() {
    let served = Served::new();
    let path = "/Section?measure=sum:declared&missing=true";
    let before = served.facets(path);
    let added = PREFIXES.to_owned() + &section("Section", "s99", 7, "ex:declared 100 ;");
    served
        .engine
        .load(RdfFormat::Turtle, added.as_bytes())
        .unwrap();
    // The data before the write, or already the data after it.
    let next = served.facets(path);
    let expected = if next["stale"] == true { 12.8 } else { 112.8 };
    assert_eq!(next["sums"]["declared"]["sum"], expected, "{next}");
    assert_eq!(before["sums"]["declared"]["sum"], 12.8);
    served.handle.warm_map("kg").unwrap();
    for _ in 0..100 {
        let after = served.facets(path);
        if after["stale"].is_null() {
            same(&after, "declared", &served.highest("declared", ""), "after");
            assert_eq!(after["sums"]["declared"]["sum"], 112.8);
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("still stale");
}
