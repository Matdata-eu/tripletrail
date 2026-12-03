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
