//! GeoSPARQL properties computed from geometries (`?g geo:hasMetricLength ?l`).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const DATA: &str = r#"
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix ex: <http://example.org/> .

ex:track geo:hasDefaultGeometry ex:trackGeom .
ex:trackGeom geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> LINESTRING(0 0, 300 400)"^^geo:wktLiteral .
ex:yard geo:hasGeometry ex:yardGeom .
ex:yardGeom geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 10 0, 10 20, 0 20, 0 0))"^^geo:wktLiteral .
ex:signal geo:hasDefaultGeometry ex:signalGeom .
ex:signalGeom geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POINT(5 5)"^^geo:wktLiteral ;
    geo:hasMetricSize 1.5 .
"#;

fn rows(e: &Engine, q: &str) -> Vec<Vec<String>> {
    let q = format!(
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#> PREFIX ex: <http://example.org/> {q}"
    );
    let QueryResults::Solutions(s) = e.query(&q).unwrap() else {
        panic!()
    };
    let vars: Vec<_> = s.variables().to_vec();
    let mut out: Vec<Vec<String>> = s
        .map(|r| {
            let r = r.unwrap();
            vars.iter()
                .map(|v| match r.get(v) {
                    Some(tripletrail::oxigraph::model::Term::Literal(l)) => l.value().to_owned(),
                    Some(t) => t.to_string(),
                    None => "-".to_owned(),
                })
                .collect()
        })
        .collect();
    out.sort();
    out
}

fn engine() -> Engine {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    e
}

#[test]
fn computed_from_geometry() {
    let e = engine();
    assert_eq!(
        rows(&e, "SELECT ?l WHERE { ex:track geo:hasMetricLength ?l }"),
        [["500"]]
    );
    assert_eq!(
        rows(&e, "SELECT ?l WHERE { ex:trackGeom geo:hasLength ?l }"),
        [["500"]]
    );
    // A feature without a default geometry uses its geometries.
    assert_eq!(
        rows(
            &e,
            "SELECT ?a ?p WHERE { ex:yard geo:hasMetricArea ?a ; geo:hasMetricPerimeterLength ?p }"
        ),
        [["200", "60"]]
    );
    assert_eq!(
        rows(&e, "SELECT ?d WHERE { ex:yardGeom geo:dimension ?d }"),
        [["2"]]
    );
    // Other triples in the group join as usual, and SELECT * shows no helper variables.
    assert_eq!(
        rows(
            &e,
            "SELECT * WHERE { ?f geo:hasDefaultGeometry ?g . ?g geo:hasMetricSize ?s }"
        ),
        [
            [
                "<http://example.org/signal>",
                "<http://example.org/signalGeom>",
                "1.5"
            ],
            [
                "<http://example.org/track>",
                "<http://example.org/trackGeom>",
                "500"
            ],
        ]
    );
}

#[test]
fn asserted_values_win_and_constants_filter() {
    let e = engine();
    // ex:signalGeom asserts 1.5, which replaces the computed 0.
    assert_eq!(
        rows(&e, "SELECT ?s WHERE { ex:signalGeom geo:hasMetricSize ?s }"),
        [["1.5"]]
    );
    assert_eq!(
        rows(
            &e,
            "SELECT ?g WHERE { ?g geo:asWKT ?w . ?g geo:hasMetricSize 500.0 }"
        ),
        [["<http://example.org/trackGeom>"]]
    );
    assert_eq!(
        rows(
            &e,
            "SELECT ?g WHERE { ?g geo:asWKT ?w ; geo:hasMetricLength ?l FILTER(?l > 100) }"
        ),
        [["<http://example.org/trackGeom>"]]
    );
}

/// A feature with several geometries and no default geometry stands for one of them, so a
/// value computed from its geometry is one value (#526): a source geometry before a derived
/// one, then the smaller metric accuracy, then the most coordinates.
#[test]
fn a_feature_with_several_geometries_has_one_value() {
    let e = Engine::new().unwrap();
    e.load(
        RdfFormat::Turtle,
        r#"
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix prov: <http://www.w3.org/ns/prov#> .
@prefix ex: <http://example.org/> .
ex:derived geo:hasGeometry ex:derived200 , ex:derived100 .
ex:derived200 prov:wasDerivedFrom ex:derived100 ;
    geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 10 0, 10 20, 0 20, 0 0))"^^geo:wktLiteral .
ex:derived100 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))"^^geo:wktLiteral .
ex:accurate geo:hasGeometry ex:accurate200 , ex:accurate100 , ex:accurate50 .
ex:accurate200 geo:hasMetricSpatialAccuracy 0.5 ;
    geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 10 0, 10 20, 0 20, 0 0))"^^geo:wktLiteral .
ex:accurate100 geo:hasMetricSpatialAccuracy 2.0 ;
    geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))"^^geo:wktLiteral .
ex:accurate50 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 5 0, 5 10, 0 10, 0 0))"^^geo:wktLiteral .
ex:detailed geo:hasGeometry ex:detailed100 , ex:detailed200 .
ex:detailed100 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))"^^geo:wktLiteral .
ex:detailed200 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 5 0, 10 0, 10 20, 0 20, 0 0))"^^geo:wktLiteral .
ex:both geo:hasDefaultGeometry ex:both100 ; geo:hasGeometry ex:both100 , ex:both200 .
ex:both100 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))"^^geo:wktLiteral .
ex:both200 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/25833> POLYGON((0 0, 5 0, 10 0, 10 20, 0 20, 0 0))"^^geo:wktLiteral .
"#
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        rows(
            &e,
            "SELECT ?f ?a WHERE { VALUES ?f { ex:derived ex:accurate ex:detailed ex:both } ?f geo:hasArea ?a }"
        ),
        [
            ["<http://example.org/accurate>", "200"],
            ["<http://example.org/both>", "100"],
            ["<http://example.org/derived>", "100"],
            ["<http://example.org/detailed>", "200"],
        ]
    );
    // A constant feature, and inside EXISTS.
    assert_eq!(
        rows(&e, "SELECT ?a WHERE { ex:derived geo:hasArea ?a }"),
        [["100"]]
    );
    assert_eq!(
        rows(
            &e,
            "SELECT ?f WHERE { VALUES ?f { ex:derived ex:accurate } FILTER EXISTS { ?f geo:hasArea 100.0 } }"
        ),
        [["<http://example.org/derived>"]]
    );
}

/// The same feature in two CRSs (a Lambert 72 and a CRS84 geometry, no default geometry)
/// gives one area, and matches a relation once (#526).
#[test]
fn a_feature_in_two_crss_matches_once() {
    let e = Engine::new().unwrap();
    let lambert = rows(
        &e,
        "PREFIX geof: <http://www.opengis.net/def/function/geosparql/> SELECT ?w WHERE { \
         BIND(geof:transform(\"POLYGON((4.35 50.84, 4.36 50.84, 4.36 50.85, 4.35 50.84))\"^^geo:wktLiteral, \
         <http://www.opengis.net/def/crs/EPSG/0/31370>) AS ?w) }",
    );
    let lambert = &lambert[0][0];
    e.load(
        RdfFormat::Turtle,
        format!(
            r#"
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix ex: <http://example.org/> .
ex:square a ex:Thing ; geo:hasGeometry ex:crs84 , ex:lambert .
ex:crs84 geo:asWKT "POLYGON((4.35 50.84, 4.36 50.84, 4.36 50.85, 4.35 50.84))"^^geo:wktLiteral .
ex:lambert geo:asWKT "{lambert}"^^geo:wktLiteral .
ex:brussels a ex:Zone ; geo:hasGeometry ex:zone .
ex:zone geo:asWKT "POLYGON((4.3 50.8, 4.4 50.8, 4.4 50.9, 4.3 50.9, 4.3 50.8))"^^geo:wktLiteral .
"#
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        rows(
            &e,
            "SELECT ?f WHERE { ?f a ex:Thing ; geo:hasMetricArea ?a }"
        ),
        [["<http://example.org/square>"]]
    );
    for relation in ["sfWithin", "sfIntersects", "ehInside"] {
        assert_eq!(
            rows(
                &e,
                &format!(
                    "SELECT ?f ?z WHERE {{ ?f a ex:Thing . ?z a ex:Zone . ?f geo:{relation} ?z }}"
                )
            ),
            [[
                "<http://example.org/square>",
                "<http://example.org/brussels>"
            ]],
            "{relation}"
        );
    }
    assert_eq!(
        rows(
            &e,
            "SELECT ?f WHERE { ?f a ex:Thing ; geo:sfWithin ex:brussels }"
        ),
        [["<http://example.org/square>"]]
    );
}

/// A path or a blank node from a feature to a computed property of its geometry gives what
/// the form with a named geometry gives (#1743): not every geometry's value for each feature.
#[test]
fn paths_and_blank_nodes_link_the_geometry() {
    const FEATURES: &str = r#"
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix ex: <http://example.org/> .
ex:p1 a ex:Pipe ; ex:in ex:zone ; geo:hasGeometry ex:g1 .
ex:g1 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> LINESTRING(172000 173000, 172100 173000)"^^geo:wktLiteral .
ex:p2 a ex:Pipe ; ex:in ex:zone ; geo:hasGeometry ex:g2 .
ex:g2 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> LINESTRING(172000 173000, 172000 173250)"^^geo:wktLiteral .
ex:p3 a ex:Tank ; ex:in ex:zone ; geo:hasGeometry ex:g3 , [
    geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(172050 173000)"^^geo:wktLiteral ] .
ex:g3 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POLYGON((172000 173000, 172010 173000, 172010 173020, 172000 173000))"^^geo:wktLiteral .
"#;
    // One property the data gives for a geometry, so that the asserted values are read too.
    const ASSERTED: &str = r#"
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix ex: <http://example.org/> .
ex:g1 geo:hasMetricLength 7.0 ; geo:dimension 9 .
"#;
    let properties = [
        "hasMetricLength",
        "hasLength",
        "hasMetricArea",
        "hasArea",
        "hasMetricPerimeterLength",
        "hasPerimeterLength",
        "hasMetricSize",
        "hasSize",
        "dimension",
        "coordinateDimension",
        "spatialDimension",
        "isEmpty",
        "isSimple",
    ];
    // Each form with a named variable, then those that must give the same rows.
    let forms: [(&str, &[&str]); 9] = [
        (
            "SELECT ?f ?m { ?f geo:hasGeometry ?g . ?g @ ?m }",
            &[
                "SELECT ?f ?m { ?f geo:hasGeometry/@ ?m }",
                "SELECT ?f ?m { ?f geo:hasGeometry [ @ ?m ] }",
                "SELECT * { ?f geo:hasGeometry/@ ?m }",
                "SELECT ?f ?m { ?f geo:hasGeometry _:g . _:g @ ?m }",
            ],
        ),
        (
            "SELECT ?m { ex:p1 geo:hasGeometry ?g . ?g @ ?m }",
            &["SELECT ?m { ex:p1 geo:hasGeometry/@ ?m }"],
        ),
        (
            "SELECT ?m { ?f ex:in ex:zone . ?f geo:hasGeometry ?g . ?g @ ?m }",
            &[
                "SELECT ?m { ex:zone ^ex:in/geo:hasGeometry/@ ?m }",
                "SELECT ?m { [ ex:in ex:zone ; geo:hasGeometry [ @ ?m ] ] }",
            ],
        ),
        (
            "SELECT ?f (COUNT(?m) AS ?n) { ?f a ?c ; geo:hasGeometry ?g . ?g @ ?m } GROUP BY ?f",
            &["SELECT ?f (COUNT(?m) AS ?n) { ?f a ?c ; geo:hasGeometry/@ ?m } GROUP BY ?f"],
        ),
        (
            "SELECT ?f ?m { ?f a ?c OPTIONAL { ?f geo:hasGeometry ?g . ?g @ ?m } }",
            &["SELECT ?f ?m { ?f a ?c OPTIONAL { ?f geo:hasGeometry/@ ?m } }"],
        ),
        (
            "SELECT ?f { ?f a ?c FILTER EXISTS { ?f geo:hasGeometry ?g . ?g @ ?m FILTER(?m = 1 || ?m = false) } }",
            &[
                "SELECT ?f { ?f a ?c FILTER EXISTS { ?f geo:hasGeometry/@ ?m FILTER(?m = 1 || ?m = false) } }",
            ],
        ),
        (
            "SELECT ?f { ?f a ?c MINUS { ?f geo:hasGeometry ?g . ?g @ ?m FILTER(?m = 1 || ?m = false) } }",
            &[
                "SELECT ?f { ?f a ?c MINUS { ?f geo:hasGeometry/@ ?m FILTER(?m = 1 || ?m = false) } }",
            ],
        ),
        // With a relation triple, whose rewrite is a DISTINCT of its own.
        (
            "SELECT ?f ?h ?m { ?f geo:sfIntersects ?h ; geo:hasGeometry ?g . ?g @ ?m . ?h a ex:Tank }",
            &["SELECT ?f ?h ?m { ?f geo:sfIntersects ?h ; geo:hasGeometry/@ ?m . ?h a ex:Tank }"],
        ),
        // The value is not asked for.
        (
            "SELECT ?f { ?f geo:hasGeometry ?g . ?g @ ?m }",
            &["SELECT ?f { ?f geo:hasGeometry/@ [] }"],
        ),
    ];
    for (e, asserted) in [
        (Engine::new().unwrap(), false),
        (Engine::new().unwrap(), true),
        (Engine::new_tripletrail(), false),
        (Engine::new_tripletrail(), true),
    ] {
        e.load(RdfFormat::Turtle, FEATURES.as_bytes()).unwrap();
        if asserted {
            e.load(RdfFormat::Turtle, ASSERTED.as_bytes()).unwrap();
        }
        assert_eq!(
            rows(
                &e,
                "SELECT ?m { ex:p2 geo:hasGeometry/geo:hasMetricLength ?m }"
            )
            .len(),
            1
        );
        for property in properties {
            let property = format!("geo:{property}");
            for (named, others) in &forms {
                let expected = rows(&e, &named.replace('@', &property));
                for other in *others {
                    let other = other.replace('@', &property);
                    assert_eq!(rows(&e, &other), expected, "{other}, asserted: {asserted}");
                }
            }
        }
    }
}

/// The patterns beside a computed property narrow its geometry lookups (#2287). The rows are those
/// of the property in a sub-select of its own, which nothing narrows.
#[test]
fn patterns_beside_it_give_the_same_rows() {
    let mut data = String::from(
        "@prefix geo: <http://www.opengis.net/ont/geosparql#> . @prefix ex: <http://example.org/> .\n",
    );
    for i in 0..60 {
        let class = ["A", "B", "C"][i % 3];
        data += &format!(
            "ex:f{i} a ex:{class} ; ex:from ex:n{} , ex:n{} .\n",
            i % 7,
            i % 5
        );
        let wkt = |l: usize| {
            format!(
                "\"<http://www.opengis.net/def/crs/EPSG/0/25833> LINESTRING(0 0, {l} 0)\"^^geo:wktLiteral"
            )
        };
        // No geometry, one of its own, a default one, and one or two others.
        match i % 5 {
            0 => {}
            1 => data += &format!("ex:f{i} geo:asWKT {} .\n", wkt(i)),
            2 => {
                data += &format!(
                    "ex:f{i} geo:hasDefaultGeometry ex:g{i} ; geo:hasGeometry ex:g{i} , ex:h{i} . \
                     ex:g{i} geo:asWKT {} . ex:h{i} geo:asWKT {} .\n",
                    wkt(i),
                    wkt(2 * i)
                );
            }
            3 => {
                data += &format!(
                    "ex:f{i} geo:hasGeometry ex:g{i} . ex:g{i} geo:asWKT {} .\n",
                    wkt(i)
                );
            }
            _ => {
                data += &format!(
                    "ex:f{i} geo:hasGeometry ex:g{i} , ex:h{i} . ex:g{i} geo:asWKT {} . \
                     ex:h{i} geo:asWKT {} .\n",
                    wkt(i),
                    wkt(3 * i)
                );
            }
        }
    }
    let asserted =
        "ex:f3 geo:hasLength 7.0 . ex:f4 geo:hasLength 8.0 , 9.0 . ex:f0 geo:hasLength 1.0 .";
    for more in ["", asserted] {
        let e = Engine::new().unwrap();
        e.load(RdfFormat::Turtle, format!("{data}{more}").as_bytes())
            .unwrap();
        let alone = |v: &str, p: &str| format!("{{ SELECT ?f ?{v} WHERE {{ ?f geo:{p} ?{v} }} }}");
        let (l, p) = (alone("l", "hasLength"), alone("p", "dimension"));
        for (beside, count) in [
            ("?f a ex:A", 1),
            ("?f a ex:A ; ex:from ?n", 1),
            ("?f ex:from ?n . ?o ex:from ?n . ?o a ex:C", 1),
            ("?f ex:from [] ; a ?c", 1),
            ("VALUES ?f { ex:f2 ex:f3 ex:f4 ex:f5 ex:f99 }", 1),
            ("VALUES ?f { ex:f2 ex:f2 ex:f4 }", 1),
            ("VALUES ?c { ex:A ex:B } ?f a ?c", 1),
            ("?f a ex:A ; ex:from ?n", 2),
            ("VALUES ?f { ex:f2 ex:f3 ex:f4 }", 2),
            ("?f a ex:B OPTIONAL { ?f ex:from ex:n1 , ?n }", 2),
            ("?o a ex:A", 1),
        ] {
            let (near, far) = if count == 1 {
                ("?f geo:hasLength ?l".to_owned(), l.clone())
            } else {
                (
                    "?f geo:hasLength ?l ; geo:dimension ?p".to_owned(),
                    format!("{l} {p}"),
                )
            };
            let near = rows(&e, &format!("SELECT * WHERE {{ {beside} . {near} }}"));
            let far = rows(&e, &format!("SELECT * WHERE {{ {beside} {far} }}"));
            assert!(!far.is_empty(), "{beside}");
            assert_eq!(near, far, "{beside}, {count}, {more}");
        }
        // The value is given: a constant, and a variable the patterns beside it bind.
        assert_eq!(
            rows(&e, "SELECT ?f WHERE { ?f a ex:B ; geo:hasLength 13.0 }"),
            [["<http://example.org/f13>"]]
        );
        assert_eq!(
            rows(
                &e,
                "SELECT ?f WHERE { VALUES (?f ?l) { (ex:f13 13.0) (ex:f8 9.0) } ?f geo:hasLength ?l }"
            ),
            rows(
                &e,
                &format!(
                    "SELECT ?f WHERE {{ VALUES (?f ?l) {{ (ex:f13 13.0) (ex:f8 9.0) }} {l} }}"
                )
            ),
        );
    }
}
