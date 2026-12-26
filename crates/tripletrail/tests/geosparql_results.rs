//! Results of GeoSPARQL functions as other engines write them (#372): an empty literal is an
//! empty geometry, set operations on areas give clean coordinates and the simplest type,
//! convex hulls start where JTS starts them, and a GML input gives a GML result.

use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

fn one(query: &str) -> String {
    let e = Engine::new_tripletrail();
    let query = format!(
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
         {query}"
    );
    let QueryResults::Solutions(mut s) = e.query(&query).unwrap() else {
        panic!("not a SELECT")
    };
    let row = s.next().unwrap().unwrap();
    row.iter()
        .next()
        .map(|(_, t)| t.to_string())
        .unwrap_or_default()
}

const A: &str = r#""<http://www.opengis.net/def/crs/OGC/1.3/CRS84> Polygon((-83.6 34.1, -83.2 34.1, -83.2 34.5, -83.6 34.5, -83.6 34.1))"^^geo:wktLiteral"#;
const B: &str =
    r#""Polygon((-83.6 34.1, -83.4 34.1, -83.4 34.3, -83.6 34.3, -83.6 34.1))"^^geo:wktLiteral"#;

#[test]
fn empty_literals_are_empty_geometries() {
    assert_eq!(
        one(
            r#"SELECT ?x { BIND(geof:sfEquals(""^^geo:wktLiteral, "LINESTRING EMPTY"^^geo:wktLiteral) AS ?x) }"#
        ),
        r#""true"^^<http://www.w3.org/2001/XMLSchema#boolean>"#
    );
    assert_eq!(
        one(r#"SELECT ?x { BIND(geof:sfEquals(""^^geo:gmlLiteral, ""^^geo:gmlLiteral) AS ?x) }"#),
        r#""true"^^<http://www.w3.org/2001/XMLSchema#boolean>"#
    );
}

#[test]
fn set_operations_give_clean_polygons() {
    let r = one(&format!(
        "SELECT ?x {{ BIND(geof:intersection({A}, {B}) AS ?x) }}"
    ));
    assert_eq!(
        r,
        r#""POLYGON((-83.6 34.3,-83.4 34.3,-83.4 34.1,-83.6 34.1,-83.6 34.3))"^^<http://www.opengis.net/ont/geosparql#wktLiteral>"#
    );
    let r = one(&format!(
        "SELECT ?x {{ BIND(geof:difference({A}, {B}) AS ?x) }}"
    ));
    assert!(r.starts_with("\"POLYGON(("), "{r}");
    assert!(!r.contains("0000000"), "{r}");
}

#[test]
fn convex_hull_starts_at_the_lowest_point_clockwise() {
    assert_eq!(
        one(&format!("SELECT ?x {{ BIND(geof:convexHull({A}) AS ?x) }}")),
        r#""POLYGON((-83.6 34.1,-83.6 34.5,-83.2 34.5,-83.2 34.1,-83.6 34.1))"^^<http://www.opengis.net/ont/geosparql#wktLiteral>"#
    );
}

#[test]
fn gml_in_gives_gml_out() {
    let gml = r#""<gml:Polygon xmlns:gml='http://www.opengis.net/ont/gml' srsName='http://www.opengis.net/def/crs/OGC/1.3/CRS84'><gml:exterior><gml:LinearRing><gml:posList>-83.6 34.1 -83.2 34.1 -83.2 34.5 -83.6 34.5 -83.6 34.1</gml:posList></gml:LinearRing></gml:exterior></gml:Polygon>"^^geo:gmlLiteral"#;
    let r = one(&format!("SELECT ?x {{ BIND(geof:boundary({gml}) AS ?x) }}"));
    assert!(
        r.ends_with("^^<http://www.opengis.net/ont/geosparql#gmlLiteral>"),
        "{r}"
    );
    assert!(r.contains("<gml:LineString"), "{r}");
    assert!(r.contains("http://www.opengis.net/ont/gml"), "{r}");
}

#[test]
fn geodesic_area_ignores_ring_direction() {
    let area = |wkt: &str| -> f64 {
        let r = one(&format!(
            r#"SELECT ?x {{ BIND(geof:area("{wkt}"^^geo:wktLiteral) AS ?x) }}"#
        ));
        r.trim_start_matches('"')
            .split('"')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let ccw = area("POLYGON((4 50,5 50,5 51,4 51,4 50))");
    let cw = area("POLYGON((4 50,4 51,5 51,5 50,4 50))");
    assert!((ccw - 7.89e9).abs() < 1e8, "{ccw}");
    assert!((cw - ccw).abs() < 1.0, "{cw} {ccw}");
    // Set operation results are written clockwise, as GEOS does.
    let sq = r#""POLYGON((4 50,5 50,5 51,4 51,4 50))"^^geo:wktLiteral"#;
    let r = one(&format!(
        "SELECT ?x {{ BIND(geof:area(geof:intersection({sq}, {sq})) AS ?x) }}"
    ));
    let v: f64 = r
        .trim_start_matches('"')
        .split('"')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!((v - ccw).abs() < 1.0, "{v} {ccw}");
    let r = one(&format!(
        "SELECT ?x {{ BIND(geof:area(geof:convexHull({sq})) AS ?x) }}"
    ));
    let v: f64 = r
        .trim_start_matches('"')
        .split('"')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!((v - ccw).abs() < 1.0, "{v} {ccw}");
}

/// The edges of a thin polygon bend by more than its width. The expected areas are
/// GeographicLib's for the same rings.
#[test]
fn a_thin_polygon_has_a_small_area() {
    let area = |wkt: &str| -> f64 {
        let r = one(&format!(
            r#"SELECT ?x {{ BIND(geof:metricArea("{wkt}"^^geo:wktLiteral) AS ?x) }}"#
        ));
        r.split('"').nth(1).unwrap().parse().unwrap()
    };
    let near = |wkt: &str, expected: f64| {
        let found = area(wkt);
        let off = (found - expected).abs();
        assert!(
            off < 0.01 + expected * 1e-9,
            "{wkt}: {found}, not {expected}"
        );
    };
    let thin = "(5.33 40.30,5.34 40.31,5.335 40.30500001,5.33 40.30)";
    let back = "(5.33 40.30,5.335 40.30500001,5.34 40.31,5.33 40.30)";
    near(&format!("POLYGON({thin})"), 22.13);
    near(&format!("POLYGON({back})"), 22.13);
    // Its vertices are on one line.
    near(
        "POLYGON((5.33 40.30,5.335 40.305,5.34 40.31,5.33 40.30))",
        22.60,
    );
    // Over the 180 degree meridian.
    let over = "(179.995 40.30,-179.995 40.31,180 40.30500001,179.995 40.30)";
    near(&format!("POLYGON({over})"), 22.13);
    near(&format!("MULTIPOLYGON(({thin}),({over}))"), 44.26);
    near(
        &format!("GEOMETRYCOLLECTION(POLYGON({thin}),POINT(1 1))"),
        22.13,
    );
    // The long edge goes over the north of the Earth, past the third vertex.
    near("POLYGON((0 50,170 50,85 60,0 50))", 13_536_621_064_338.97);
    // A thin hole takes a little away.
    let square = "(5 40,6 40,6 41,5 41,5 40)";
    near(&format!("POLYGON({square})"), 9_412_788_745.69);
    near(&format!("POLYGON({square},{thin})"), 9_412_788_723.56);
    near(&format!("POLYGON({square},{back})"), 9_412_788_723.56);
    // Most of the Earth stays most of the Earth, whichever way it is drawn.
    let mut most = vec![
        "-180 -80", "-90 -80", "0 -80", "90 -80", "180 -80", "180 80", "90 80", "0 80", "-90 80",
        "-180 80", "-180 -80",
    ];
    let expected = 510_065_621_724_088.4 - 5_014_540_062_339.75;
    near(&format!("POLYGON(({}))", most.join(",")), expected);
    most.reverse();
    near(&format!("POLYGON(({}))", most.join(",")), expected);
}

/// Two parcels: the length of the border they share, a common neighbour query (#2345).
#[test]
fn a_shared_border_has_a_length() {
    let a = r#""<http://www.opengis.net/def/crs/EPSG/0/31370> POLYGON((0 0,20 0,20 20,0 20,0 0))"^^geo:wktLiteral"#;
    let b = r#""<http://www.opengis.net/def/crs/EPSG/0/31370> POLYGON((20 5,40 5,40 30,20 30,20 5))"^^geo:wktLiteral"#;
    for f in ["geof:intersection", "st:ST_Intersection"] {
        let r = one(&format!(
            "PREFIX st: <http://w3id.org/tripletrail/st#>
             SELECT ?x {{ BIND(st:ST_Length({f}({a}, {b})) AS ?x) }}"
        ));
        assert!(
            r.starts_with("\"15\"") || r.starts_with("\"15.0"),
            "{f}: {r}"
        );
    }
}
