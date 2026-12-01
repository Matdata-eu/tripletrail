//! Spatial joins on term ids read the boxes of a side's geographic geometries from the feature
//! table (#679): the answers stay those of the evaluator (Oxigraph, which joins pair by pair),
//! whatever the CRSs, the links and the graphs of the geometries.

use std::fmt::Write;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::spatial::Decision;

const PREFIXES: &str = "PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX ex: <http://example.com/>
";

/// 1,600 spots on a grid near 50° N and 400 zones, each around four spots, in a mix of CRSs and
/// shapes, with the cases the table must not change: a feature with two geometries (one by
/// `geo:hasDefaultGeometry`), two geometry nodes with the same literal, empty and broken
/// literals, a geometry in a named graph, and spots without a class.
fn data() -> String {
    let mut ttl = String::from(PREFIXES);
    let lambert = |lon: f64, lat: f64| {
        // Near enough for a test: Belgian Lambert 72 around 4.35° E, 50.85° N.
        (
            149_000.0 + (lon - 4.35) * 70_400.0,
            170_000.0 + (lat - 50.85) * 111_200.0,
        )
    };
    for i in 0..1600 {
        let (lon, lat) = (4.30 + (i % 40) as f64 * 0.002, 50.80 + (i / 40) as f64 * 0.002);
        let wkt = match i % 5 {
            0 => format!("POINT({lon} {lat})"),
            1 => format!("<http://www.opengis.net/def/crs/EPSG/0/4326> POINT({lat} {lon})"),
            2 => {
                let (x, y) = lambert(lon, lat);
                format!("<http://www.opengis.net/def/crs/EPSG/0/31370> POINT({x} {y})")
            }
            3 => format!("<http://www.opengis.net/def/crs/EPSG/0/4258> POINT({lat} {lon})"),
            _ => format!(
                "LINESTRING({lon} {lat}, {} {})",
                lon + 0.0004,
                lat + 0.0003
            ),
        };
        let _ = writeln!(
            ttl,
            "ex:s{i} a ex:Spot ; geo:hasGeometry ex:s{i}g . ex:s{i}g geo:asWKT \"{wkt}\"^^geo:wktLiteral ."
        );
    }
    for i in 0..400 {
        let (lon, lat) = (
            4.30 + (i % 20) as f64 * 0.004 - 0.0005,
            50.80 + (i / 20) as f64 * 0.004 - 0.0005,
        );
        let (lon1, lat1) = (lon + 0.003, lat + 0.003);
        let wkt = if i % 3 == 0 {
            let ((x0, y0), (x1, y1)) = (lambert(lon, lat), lambert(lon1, lat1));
            format!(
                "<http://www.opengis.net/def/crs/EPSG/0/31370> POLYGON(({x0} {y0}, {x1} {y0}, {x1} {y1}, {x0} {y1}, {x0} {y0}))"
            )
        } else {
            format!("POLYGON(({lon} {lat}, {lon1} {lat}, {lon1} {lat1}, {lon} {lat1}, {lon} {lat}))")
        };
        let _ = writeln!(
            ttl,
            "ex:z{i} a ex:Zone ; geo:hasGeometry ex:z{i}g . ex:z{i}g geo:asWKT \"{wkt}\"^^geo:wktLiteral ."
        );
    }
    ttl.push_str(
        r#"
ex:s0 geo:hasDefaultGeometry ex:s0d . ex:s0d geo:asWKT "POINT(4.305 50.801)"^^geo:wktLiteral .
ex:s1 geo:hasGeometry ex:s1h . ex:s1h geo:asWKT "POINT(4.302 50.8)"^^geo:wktLiteral .
ex:empty a ex:Spot ; geo:hasGeometry ex:eg . ex:eg geo:asWKT "POINT EMPTY"^^geo:wktLiteral .
ex:broken a ex:Spot ; geo:hasGeometry ex:bg . ex:bg geo:asWKT "POINT(4.31"^^geo:wktLiteral .
ex:loose geo:hasGeometry ex:lg . ex:lg geo:asWKT "POINT(4.305 50.801)"^^geo:wktLiteral .
GRAPH ex:other { ex:far a ex:Spot ; geo:hasGeometry ex:fg . ex:fg geo:asWKT "POINT(4.305 50.801)"^^geo:wktLiteral . }
"#,
    );
    ttl
}

fn rows(e: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!()
    };
    let mut out: Vec<String> = s
        .map(|r| {
            r.unwrap()
                .iter()
                .map(|(v, t)| format!("{v}={t}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

#[test]
fn joins_read_side_boxes_from_the_feature_table() {
    let tt = Engine::new_tripletrail();
    tt.load(RdfFormat::TriG, data().as_bytes()).unwrap();
    let ox = Engine::new_oxigraph().unwrap();
    ox.load(RdfFormat::TriG, data().as_bytes()).unwrap();
    let queries = [
        "SELECT (COUNT(*) AS ?n) WHERE { ?s a ex:Spot ; geo:hasGeometry/geo:asWKT ?w1 . \
         ?z a ex:Zone ; geo:hasGeometry/geo:asWKT ?w2 FILTER(geof:sfIntersects(?w1, ?w2)) }",
        "SELECT ?z (COUNT(?s) AS ?n) WHERE { ?s a ex:Spot ; geo:hasGeometry/geo:asWKT ?w1 . \
         ?z a ex:Zone ; geo:hasGeometry/geo:asWKT ?w2 FILTER(geof:sfWithin(?w1, ?w2)) } GROUP BY ?z",
        "SELECT ?s ?g ?z WHERE { ?s a ex:Spot ; geo:hasGeometry ?g . ?g geo:asWKT ?w1 . \
         ?z a ex:Zone ; geo:hasGeometry/geo:asWKT ?w2 FILTER(geof:sfWithin(?w1, ?w2)) }",
        "SELECT ?s ?z WHERE { ?s a ex:Spot ; geo:hasDefaultGeometry/geo:asWKT ?w1 . \
         ?z a ex:Zone ; geo:hasGeometry/geo:asWKT ?w2 FILTER(geof:sfWithin(?w1, ?w2)) }",
        "SELECT (COUNT(*) AS ?n) WHERE { ?s a ex:Spot ; geo:hasGeometry/geo:asWKT ?w1 . \
         ?t a ex:Spot ; geo:hasGeometry/geo:asWKT ?w2 \
         FILTER(?s != ?t && geof:distance(?w1, ?w2, uom:metre) < 150) }",
        "SELECT (COUNT(*) AS ?n) WHERE { GRAPH ex:other { ?s a ex:Spot ; geo:hasGeometry/geo:asWKT ?w1 } \
         ?z a ex:Zone ; geo:hasGeometry/geo:asWKT ?w2 FILTER(geof:sfWithin(?w1, ?w2)) }",
    ];
    for q in queries {
        let got = rows(&tt, q);
        let want = rows(&ox, q);
        assert_eq!(got, want, "{q}");
        assert!(!got.is_empty(), "nothing: {q}");
    }
    // The first query is joined on term ids, so its sides read the table.
    rows(&tt, queries[0]);
    let decisions = tt.last_spatial_stats().decisions;
    assert!(
        decisions
            .iter()
            .any(|d| matches!(d, Decision::IdJoin { .. })),
        "{decisions:?}"
    );
    let tripletrail::store::Dataset::TripleTrail(store) = tt.store() else {
        panic!()
    };
    assert!(store.features_built() > 0, "the sides read the table");
}
