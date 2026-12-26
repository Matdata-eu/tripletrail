//! Measures in metres in every kind of coordinate system, and what the user is told when there
//! is no value or a doubtful one (#2248, #2249, #2262, #2282).

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use std::sync::Arc;
use tripletrail::Engine;
use tripletrail::geo::{MixedCrs, noting_mixed_crs};

const PREFIXES: &str = "\
PREFIX ex: <http://example.org/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st: <http://w3id.org/tripletrail/st#>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
";

fn epsg(code: u32) -> String {
    format!("http://www.opengis.net/def/crs/EPSG/0/{code}")
}

/// Each row's values, `-` for an unbound one, and the warning.
fn ask(engine: &Engine, query: &str) -> (Vec<Vec<String>>, Option<String>) {
    let notes = Arc::new(MixedCrs::default());
    let rows = noting_mixed_crs(Some(Arc::clone(&notes)), || {
        let QueryResults::Solutions(rows) = engine.query(&format!("{PREFIXES}{query}")).unwrap()
        else {
            panic!("not a SELECT");
        };
        rows.map(|row| {
            let row = row.unwrap();
            row.values()
                .iter()
                .map(|v| match v {
                    None => "-".to_owned(),
                    Some(oxigraph::model::Term::Literal(l)) => l.value().to_owned(),
                    Some(other) => other.to_string(),
                })
                .collect()
        })
        .collect()
    });
    (rows, notes.warning())
}

fn engine(wkts: &[String]) -> Engine {
    let mut ttl = "@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n".to_owned();
    for (n, wkt) in wkts.iter().enumerate() {
        ttl.push_str(&format!(
            "<http://example.org/g{n}> geo:asWKT \"{wkt}\"^^geo:wktLiteral .\n"
        ));
    }
    let engine = Engine::new().unwrap();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    engine
}

/// NAD83, ED50 and a code that does not exist (longitudes and latitudes that are not known), and
/// a projected code that is not known: no value, not the raw numbers.
#[test]
fn a_measure_in_an_unknown_system_has_no_value() {
    for code in [4269, 4230, 999_999, 3785] {
        let engine = engine(&[
            format!("<{}> LINESTRING(4 50, 4.02 50.007)", epsg(code)),
            format!(
                "<{}> POLYGON((4 50, 4.02 50, 4.02 50.007, 4 50))",
                epsg(code)
            ),
        ]);
        for measure in [
            "geof:metricLength(?g)",
            "geof:length(?g, uom:metre)",
            "st:ST_LengthSpheroid(?g)",
            "geof:metricSize(?g)",
            "geof:distance(?g, st:ST_Translate(?g, 1, 1), uom:metre)",
        ] {
            let (rows, warning) = ask(
                &engine,
                &format!("SELECT ({measure} AS ?m) {{ ex:g0 geo:asWKT ?g }}"),
            );
            assert_eq!(rows, [["-"]], "{code} {measure}");
            let warning = warning.unwrap_or_default();
            assert!(
                warning.contains(&format!("EPSG:{code}")),
                "{measure}: {warning}"
            );
        }
        for measure in [
            "geof:metricArea(?g)",
            "geof:area(?g, uom:squareMetre)",
            "geof:metricPerimeter(?g)",
            "geof:perimeter(?g, uom:metre)",
            "geof:metricSize(?g)",
        ] {
            let query = format!("SELECT ({measure} AS ?m) {{ ex:g1 geo:asWKT ?g }}");
            // The second time from the value kept with the geometry.
            for _ in 0..2 {
                let (rows, warning) = ask(&engine, &query);
                assert_eq!(rows, [["-"]], "{code} {measure}");
                assert!(warning.is_some(), "{code} {measure}");
            }
        }
        for property in ["hasMetricLength", "hasMetricArea"] {
            let (rows, warning) = ask(
                &engine,
                &format!("SELECT ?m {{ ex:g1 geo:asWKT ?w ; geo:{property} ?m }}"),
            );
            assert!(rows.iter().all(|r| r == &["-"]), "{property}: {rows:?}");
            assert!(warning.is_some(), "{property}");
        }
    }
}

/// US survey feet are converted, as `geof:distance` converts them.
#[test]
fn a_length_in_feet_is_given_in_metres() {
    let engine = engine(&[
        format!("<{}> LINESTRING(985000 200000, 986000 200000)", epsg(2263)),
        format!(
            "<{}> POLYGON((985000 200000, 986000 200000, 986000 201000, 985000 201000, 985000 200000))",
            epsg(2263)
        ),
    ]);
    let (rows, warning) = ask(
        &engine,
        "SELECT (ROUND(geof:metricLength(?l) * 1000) AS ?m) (ROUND(geof:metricArea(?a)) AS ?m2) \
         (ROUND(geof:metricPerimeter(?a)) AS ?p) { ex:g0 geo:asWKT ?l . ex:g1 geo:asWKT ?a }",
    );
    assert_eq!(rows, [["304801", "92903", "1219"]]);
    assert_eq!(warning, None);
}

/// A search within a distance finds the same with the spatial index as row by row, where a metre
/// takes the most units of the projection: at the equator of the cylindrical equal-area ones, and
/// at the edge of Equal Earth.
#[test]
fn a_search_in_a_world_equal_area_projection_finds_all() {
    for (code, lon, lat) in [
        (6933, 10.0, 0.0),
        (6933, 10.0, 60.0),
        (8857, 179.0, -25.0),
        (8857, 5.0, 50.0),
    ] {
        let mut values = String::new();
        for i in -12..=12 {
            for j in -12..=12 {
                let (x, y) = (lon + f64::from(i) * 0.001, lat + f64::from(j) * 0.001);
                values.push_str(&format!("\"POINT({x} {y})\"^^geo:wktLiteral "));
            }
        }
        let points: Vec<String> = ask(
            &Engine::new().unwrap(),
            &format!(
                "SELECT (STR(geof:transform(?p, <{}>)) AS ?w) {{ VALUES ?p {{ {values} }} }}",
                epsg(code)
            ),
        )
        .0
        .concat();
        let centre = points[points.len() / 2].clone();
        let engine = engine(&points);
        let d = format!("geof:distance(?w, \"{centre}\"^^geo:wktLiteral, uom:metre)");
        let near = ask(
            &engine,
            &format!("SELECT ?g {{ ?g geo:asWKT ?w FILTER({d} < 800) }} ORDER BY ?g"),
        );
        let slow = ask(
            &engine,
            &format!(
                "SELECT ?g {{ ?g geo:asWKT ?w BIND({d} AS ?d) FILTER(?d + 0 < 800) }} ORDER BY ?g"
            ),
        );
        assert!(near.0.len() > 100, "{code} {lat}: {}", near.0.len());
        assert_eq!(near, slow, "{code} {lat}");
    }
}

/// Four points on a line, 150 m apart: two in RD New and two in CRS84.
fn mixed() -> Engine {
    engine(&[
        format!("<{}> POINT(155000 463000)", epsg(28992)),
        format!("<{}> POINT(155300 463000)", epsg(28992)),
        "POINT(5.389395 52.155172)".to_owned(),
        "POINT(5.393779 52.155172)".to_owned(),
    ])
}

#[test]
fn clusters_of_two_systems_have_no_value() {
    let engine = mixed();
    for (function, parameters) in [
        ("ST_ClusterDBSCAN", "st:eps 600 ; st:minpoints 1"),
        ("ST_ClusterWithinWin", "st:distance 600"),
        ("ST_ClusterKMeans", "st:k 2"),
    ] {
        let query = |geom: &str| {
            format!(
                "SELECT ?id ?cid {{ SERVICE <http://w3id.org/tripletrail/st> {{
                   [] st:function st:{function} ; {parameters} ; st:cluster_id ?cid .
                   {{ SELECT ?id ?geom {{ ?id geo:asWKT ?w BIND({geom} AS ?geom) }} }} }} }} ORDER BY ?id"
            )
        };
        let (rows, warning) = ask(&engine, &query("?w"));
        assert!(rows.iter().all(|r| r[1] == "-"), "{function}: {rows:?}");
        let warning = warning.unwrap_or_default();
        assert!(
            warning.contains("EPSG:28992") && warning.contains("CRS84"),
            "{function}: {warning}"
        );
        let (rows, warning) = ask(&engine, &query("st:ST_Transform(?w, 28992)"));
        assert_eq!(rows.len(), 4, "{function}");
        assert!(rows.iter().all(|r| r[1] != "-"), "{function}: {rows:?}");
        assert_eq!(warning, None, "{function}");
    }
}

#[test]
fn aggregates_of_two_systems_have_no_value() {
    let engine = mixed();
    for aggregate in [
        "st:ST_Extent",
        "st:ST_UnionAgg",
        "st:ST_CollectAgg",
        "st:ST_MakeLineAgg",
        "geof:aggBoundingBox",
        "geof:aggUnion",
        "geof:aggCentroid",
        "geof:aggConvexHull",
        "geof:aggBoundingCircle",
    ] {
        let (rows, warning) = ask(
            &engine,
            &format!("SELECT ({aggregate}(?w) AS ?a) {{ ?s geo:asWKT ?w }}"),
        );
        assert_eq!(rows, [["-"]], "{aggregate}");
        let warning = warning.unwrap_or_default();
        assert!(
            warning.contains("EPSG:28992") && warning.contains("CRS84"),
            "{aggregate}: {warning}"
        );
    }
}

/// X and Y are transformed and the height is copied: between NAP and the ellipsoid, or two
/// national heights, the answer says so.
#[test]
fn a_transform_between_heights_warns() {
    let engine = Engine::new().unwrap();
    let transform = |from: u32, wkt: &str, to: u32| {
        ask(
            &engine,
            &format!(
                "SELECT (geof:transform(\"<{}> {wkt}\"^^geo:wktLiteral, <{}>) AS ?a) \
                 (st:ST_Transform(\"<{0}> {wkt}\"^^geo:wktLiteral, {to}) AS ?b) {{}}",
                epsg(from),
                epsg(to)
            ),
        )
    };
    for (from, wkt, to) in [
        (7415, "POINT Z (155000 463000 3)", 4937),
        (4937, "POINT Z (52.155 5.387 46.3)", 7415),
        (6190, "POINT Z (150000 170000 3)", 7415),
    ] {
        let (rows, warning) = transform(from, wkt, to);
        assert!(rows[0].iter().all(|v| v != "-"), "{from} {to}: {rows:?}");
        let warning = warning.unwrap_or_default();
        assert!(
            warning.contains(&format!("from EPSG:{from} to EPSG:{to}")),
            "{warning}"
        );
    }
    for (from, wkt, to) in [
        // No height, the same heights, and a system that says nothing of heights.
        (7415, "POINT (155000 463000)", 4937),
        (7415, "POINT Z (155000 463000 3)", 7415),
        (28992, "POINT Z (155000 463000 3)", 31370),
    ] {
        assert_eq!(transform(from, wkt, to).1, None, "{from} {to}");
    }
}
