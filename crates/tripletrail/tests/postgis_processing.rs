//! PostGIS processing, validation, overlay and format functions under `st:`, through SPARQL.
//! Expected values come from the examples in the PostGIS reference where it has one.

use tripletrail::Engine;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX st: <http://w3id.org/tripletrail/st#>
"#;

fn value(e: &Engine, expr: &str) -> Option<String> {
    let q = format!("{PREFIXES} SELECT ({expr} AS ?v) WHERE {{}}");
    let QueryResults::Solutions(mut s) = e.query(&q).unwrap() else {
        panic!()
    };
    s.next().unwrap().unwrap().get("v").map(|t| match t {
        tripletrail::oxigraph::model::Term::Literal(l) => l.value().to_owned(),
        other => other.to_string(),
    })
}

fn wkt(s: &str) -> String {
    format!("\"{s}\"^^geo:wktLiteral")
}

fn check(e: &Engine, cases: &[(String, Option<&str>)]) {
    for (expr, expected) in cases {
        assert_eq!(value(e, expr).as_deref(), *expected, "{expr}");
    }
}

fn num(e: &Engine, expr: &str) -> f64 {
    value(e, expr)
        .unwrap_or_else(|| panic!("{expr} unbound"))
        .parse()
        .unwrap()
}

fn close(e: &Engine, expr: &str, expected: f64) {
    let v = num(e, expr);
    assert!(
        (v - expected).abs() < 1e-6,
        "{expr} = {v}, expected {expected}"
    );
}

#[test]
fn formats() {
    let e = Engine::new().unwrap();
    let p = wkt("POINT(1 2)");
    let srid = wkt("<http://www.opengis.net/def/crs/EPSG/0/25833> POINT(1 2)");
    let polyline = wkt("LINESTRING(-120.2 38.5,-120.95 40.7,-126.453 43.252)");
    check(
        &e,
        &[
            (format!("st:ST_AsEWKT({p})"), Some("SRID=4326;POINT(1 2)")),
            (
                format!("st:ST_AsEWKT({srid})"),
                Some("SRID=25833;POINT(1 2)"),
            ),
            (
                format!("st:ST_AsBinary({p})"),
                Some("0101000000000000000000F03F0000000000000040"),
            ),
            (
                format!("st:ST_AsHEXEWKB({p})"),
                Some("0101000020E6100000000000000000F03F0000000000000040"),
            ),
            (
                "st:ST_GeomFromWKB(\"0101000000000000000000F03F0000000000000040\")".into(),
                Some("POINT(1 2)"),
            ),
            (
                format!("st:ST_SRID(st:ST_GeomFromEWKB(st:ST_AsHEXEWKB({srid})))"),
                Some("25833"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_GeomFromWKB(st:ST_AsBinary({})))",
                    wkt("POLYGON((0 0,1 0,1 1,0 0))")
                ),
                Some("POLYGON((0 0,1 0,1 1,0 0))"),
            ),
            (
                format!(
                    "st:ST_Z(st:ST_GeomFromWKB(st:ST_AsBinary({})))",
                    wkt("POINT Z(1 2 3)")
                ),
                Some("3"),
            ),
            ("st:ST_GeomFromWKB(\"01\")".into(), None),
            (
                format!("st:ST_AsEncodedPolyline({polyline})"),
                Some("_p~iF~ps|U_ulLnnqC_mqNvxq`@"),
            ),
            (
                "st:ST_AsText(st:ST_LineFromEncodedPolyline(\"_p~iF~ps|U_ulLnnqC_mqNvxq`@\"))"
                    .into(),
                Some("LINESTRING(-120.2 38.5,-120.95 40.7,-126.453 43.252)"),
            ),
            (
                format!("st:ST_GeoHash({})", wkt("POINT(-126 48)")),
                Some("c0w3hf1s70w3hf1s70w3"),
            ),
            (
                format!("st:ST_GeoHash({}, 5)", wkt("POINT(-126 48)")),
                Some("c0w3h"),
            ),
            (
                format!("st:ST_AsLatLonText({})", wkt("POINT(-3.2342342 -2.32498)")),
                Some("2°19'29.928\"S 3°14'3.243\"W"),
            ),
            (
                format!(
                    "st:ST_AsLatLonText({}, \"D.DDDDD\")",
                    wkt("POINT(-3.2342342 -2.32498)")
                ),
                Some("-2.32498 -3.23423"),
            ),
            (
                format!("st:ST_AsSVG({})", wkt("POLYGON((0 0,0 1,1 1,1 0,0 0))")),
                Some("M 0 0 L 0 -1 1 -1 1 0 Z"),
            ),
            (format!("st:ST_AsSVG({p})"), Some("cx=\"1\" cy=\"-2\"")),
            (
                format!("st:ST_AsSVG({}, 1)", wkt("LINESTRING(1 2,3 5)")),
                Some("m 1 -2 l 2 -3"),
            ),
        ],
    );
    let center = value(
        &e,
        "st:ST_AsText(st:ST_PointFromGeoHash(\"9qqj7nmxncgyy4d0dbxqz0\"))",
    )
    .unwrap();
    assert!(center.starts_with("POINT(-115.17281"), "{center}");
    close(
        &e,
        "st:ST_XMin(st:ST_GeomFromGeoHash(\"c0w3h\"))",
        -126.03515625,
    );
}

/// Every `*FromText` constructor keeps an SRID given beside the text (#1744).
#[test]
fn text_constructors_take_an_srid() {
    let e = Engine::new().unwrap();
    for (name, text) in [
        ("ST_GeomFromText", "POINT(172000 173000)"),
        ("ST_GeometryFromText", "POINT(172000 173000)"),
        ("ST_WKTToSQL", "POINT(172000 173000)"),
        ("ST_PointFromText", "POINT(172000 173000)"),
        ("ST_LineFromText", "LINESTRING(0 0,1 1)"),
        ("ST_PolygonFromText", "POLYGON((0 0,1 0,1 1,0 0))"),
        ("ST_MPointFromText", "MULTIPOINT((0 0),(1 1))"),
        ("ST_MLineFromText", "MULTILINESTRING((0 0,1 1),(2 2,3 3))"),
        ("ST_MPolyFromText", "MULTIPOLYGON(((0 0,1 0,1 1,0 0)))"),
        ("ST_GeomCollFromText", "GEOMETRYCOLLECTION(POINT(0 0))"),
        ("ST_BdPolyFromText", "MULTILINESTRING((0 0,1 0,1 1,0 0))"),
        ("ST_BdMPolyFromText", "MULTILINESTRING((0 0,1 0,1 1,0 0))"),
    ] {
        let srid = |s: &str| value(&e, &format!("st:ST_SRID(st:{name}(\"{text}\"{s}))"));
        assert_eq!(srid(", 31370").as_deref(), Some("31370"), "{name}");
        // As in PostGIS, 0 is no SRID.
        assert_eq!(srid(", 0").as_deref(), Some("4326"), "{name}");
        if !name.starts_with("ST_Bd") {
            assert_eq!(srid("").as_deref(), Some("4326"), "{name}");
        }
    }
    check(
        &e,
        &[
            (
                "st:ST_Distance(st:ST_GeomFromText(\"POINT(0 0)\", 31370), \
                 st:ST_GeomFromText(\"POINT(30 40)\", 31370))"
                    .into(),
                Some("50"),
            ),
            (
                "st:ST_AsText(st:ST_GeomFromText(\"POINT(1 2)\"))".into(),
                Some("POINT(1 2)"),
            ),
            (
                "st:ST_M(st:ST_GeomFromText(\"POINT ZM(1 2 3 4)\", 31370))".into(),
                Some("4"),
            ),
            ("st:ST_GeomFromText(\"POINT(1 2)\", \"x\")".into(), None),
        ],
    );
}

#[test]
fn constructors_and_accessors() {
    let e = Engine::new().unwrap();
    let zm = wkt("POINT ZM(1 2 3 4)");
    let holed = wkt("POLYGON((0 0, 0 10, 10 10, 10 0, 0 0), (1 1, 2 1, 2 2, 1 1))");
    check(
        &e,
        &[
            (
                "st:ST_AsText(st:ST_PointFromText(\"POINT(1 2)\"))".into(),
                Some("POINT(1 2)"),
            ),
            ("st:ST_PointFromText(\"LINESTRING(0 0,1 1)\")".into(), None),
            (
                "st:ST_SRID(st:ST_LineFromText(\"LINESTRING(0 0,1 1)\", 25833))".into(),
                Some("25833"),
            ),
            (
                "st:ST_SRID(st:ST_GeomFromEWKT(\"SRID=25833;POINT(1 2)\"))".into(),
                Some("25833"),
            ),
            (format!("st:ST_Z({zm})"), Some("3")),
            (format!("st:ST_M({zm})"), Some("4")),
            (format!("st:ST_Zmflag({zm})"), Some("3")),
            (format!("st:ST_Zmflag({})", wkt("POINT(1 2)")), Some("0")),
            (format!("st:ST_HasArc({holed})"), Some("false")),
            (format!("st:ST_NRings({holed})"), Some("2")),
            (format!("st:ST_IsPolygonCW({holed})"), Some("true")),
            (format!("st:ST_IsPolygonCCW({holed})"), Some("false")),
            (
                format!(
                    "st:ST_AsText(st:ST_MakeBox2D({}, {}))",
                    wkt("POINT(0 0)"),
                    wkt("POINT(2 1)")
                ),
                Some("POLYGON((0 0,0 1,2 1,2 0,0 0))"),
            ),
            (
                format!(
                    "st:ST_SRID(st:ST_Polygon({}, 25833))",
                    wkt("LINESTRING(0 0,1 0,1 1,0 0)")
                ),
                Some("25833"),
            ),
            (
                format!("st:ST_AsText(st:ST_ForceCollection({}))", wkt("POINT(1 2)")),
                Some("GEOMETRYCOLLECTION(POINT(1 2))"),
            ),
        ],
    );
    close(
        &e,
        "st:ST_XMin(st:ST_TileEnvelope(2, 1, 1))",
        -10_018_754.171_394_622,
    );
    close(
        &e,
        "st:ST_YMax(st:ST_TileEnvelope(2, 1, 1))",
        10_018_754.171_394_622,
    );
    close(&e, "st:ST_YMin(st:ST_TileEnvelope(2, 1, 1))", 0.0);
}

#[test]
fn measures_and_relations() {
    let e = Engine::new().unwrap();
    let sq = wkt("POLYGON((0 0,10 0,10 10,0 10,0 0))");
    close(
        &e,
        &format!(
            "st:ST_Angle({}, {}, {})",
            wkt("POINT(0 0)"),
            wkt("POINT(10 10)"),
            wkt("POINT(20 0)")
        ),
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    close(
        &e,
        &format!(
            "st:ST_Angle({}, {})",
            wkt("LINESTRING(0 0, 0.3 0.7, 1 1)"),
            wkt("LINESTRING(0 0, 0.2 0.5, 1 0)")
        ),
        std::f64::consts::FRAC_PI_4,
    );
    check(
        &e,
        &[
            (
                format!("st:ST_ContainsProperly({sq}, {})", wkt("POINT(5 5)")),
                Some("true"),
            ),
            (
                format!(
                    "st:ST_ContainsProperly({sq}, {})",
                    wkt("LINESTRING(0 0,10 0)")
                ),
                Some("false"),
            ),
            (
                "st:ST_RelateMatch(\"101202FFF\", \"TTTTTTFFF\")".into(),
                Some("true"),
            ),
            (
                "st:ST_RelateMatch(\"101202FFF\", \"FTTTTTFFF\")".into(),
                Some("false"),
            ),
            (
                format!("st:ST_PointInsideCircle({}, 0, 0, 2)", wkt("POINT(1 1)")),
                Some("true"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_LongestLine({}, {}))",
                    wkt("POINT(0 0)"),
                    wkt("LINESTRING(1 0, 5 5)")
                ),
                Some("LINESTRING(0 0,5 5)"),
            ),
            (
                format!("st:ST_Length2D({})", wkt("LINESTRING(0 0,3 4)")),
                Some("5"),
            ),
        ],
    );
}

#[test]
fn editors() {
    let e = Engine::new().unwrap();
    check(
        &e,
        &[
            (
                format!(
                    "st:ST_AsText(st:ST_RemoveRepeatedPoints({}))",
                    wkt("LINESTRING(0 0,0 0,1 1,1 1,2 2)")
                ),
                Some("LINESTRING(0 0,1 1,2 2)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_RemoveRepeatedPoints({}, 1.5))",
                    wkt("LINESTRING(0 0,1 0,2 0,5 0)")
                ),
                Some("LINESTRING(0 0,2 0,5 0)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_SnapToGrid({}, 0.001))",
                    wkt("LINESTRING(1.1115678 2.123, 4.111111 3.2374897, 4.11112 3.23748667)")
                ),
                Some("LINESTRING(1.112 2.123,4.111 3.237)"),
            ),
            // The double nearest to each decimal (#1798), with an origin too.
            (
                format!(
                    "st:ST_AsText(st:ST_SnapToGrid({}, 0.000001))",
                    wkt("POINT(4.794709123 50.942883456)")
                ),
                Some("POINT(4.794709 50.942883)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_SnapToGrid({}, 1, 2, 0.05, 10))",
                    wkt("POINT(4.16 50.9)")
                ),
                Some("POINT(4.15 52)"),
            ),
            // A buffer of one part is a polygon (#1797).
            (
                format!(
                    "st:ST_GeometryType(st:ST_Buffer({}, 1))",
                    wkt("LINESTRING(0 0, 5 0)")
                ),
                Some("ST_Polygon"),
            ),
            (
                format!(
                    "st:ST_GeometryType(st:ST_Buffer({}, 1))",
                    wkt("MULTIPOINT((0 0), (5 0))")
                ),
                Some("ST_MultiPolygon"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Snap({}, {}, 0.5))",
                    wkt("LINESTRING(0 0, 10 0.1)"),
                    wkt("POINT(10 0)")
                ),
                Some("LINESTRING(0 0,10 0)"),
            ),
            // What GEOS gives: a target that no vertex is near becomes one (#1750).
            (
                format!(
                    "st:ST_AsText(st:ST_Snap({}, {}, 0.5))",
                    wkt("LINESTRING(0 0,10 0)"),
                    wkt("POINT(5 0.1)")
                ),
                Some("LINESTRING(0 0,5 0.1,10 0)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Snap({}, {}, 2))",
                    wkt("LINESTRING(5.7 1.2,4.0 6.2)"),
                    wkt("POINT(4.3 3.1)")
                ),
                Some("LINESTRING(5.7 1.2,4.3 3.1,4 6.2)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Snap({}, {}, 2))",
                    wkt("LINESTRING(3.2 0.6,0.2 4.6,8.5 1.6,7.9 3.2)"),
                    wkt("LINESTRING(7.3 1.6,2.0 0.2,2.3 0.8)")
                ),
                Some("LINESTRING(2 0.2,2.3 0.8,0.2 4.6,7.3 1.6,7.9 3.2)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Snap({}, {}, 0.5))",
                    wkt("POLYGON ((1.8 2.6, 1.8 4.7, 3.8 8.4, 9.4 9.5, 5.5 4.2, 1.8 2.6))"),
                    wkt("LINESTRING(7.1 6.2,9.5 1.2)")
                ),
                Some("POLYGON((1.8 2.6,1.8 4.7,3.8 8.4,9.4 9.5,7.1 6.2,5.5 4.2,1.8 2.6))"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Snap({}, {}, 2))",
                    wkt("POLYGON ((7.5 0.8, 1.1 5.3, 4.6 9.6, 8.5 9.4, 9.1 4.9, 7.5 0.8))"),
                    wkt("LINESTRING(7.0 3.8,8.4 2.9,9.3 7.1)")
                ),
                Some(
                    "POLYGON((7.5 0.8,1.1 5.3,4.6 9.6,8.5 9.4,9.3 7.1,9.1 4.9,7 3.8,8.4 2.9,7.5 0.8))",
                ),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Snap({}, {}, 2))",
                    wkt("MULTIPOINT((0.8 1.5),(6.9 10.0),(1.6 0.5))"),
                    wkt("POLYGON ((9.2 0.3, 3.3 2.1, 1.3 9, 1.5 9.8, 6.4 8, 9.8 5.6, 9.2 0.3))")
                ),
                Some("MULTIPOINT((0.8 1.5),(6.9 10),(1.6 0.5))"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_TransScale({}, 1, 1, 2, 3))",
                    wkt("POINT(1 2)")
                ),
                Some("POINT(4 9)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Affine({}, 0, -1, 1, 0, 10, 0))",
                    wkt("POINT(1 2)")
                ),
                Some("POINT(8 1)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_ShiftLongitude({}))",
                    wkt("POINT(-120 30)")
                ),
                Some("POINT(240 30)"),
            ),
        ],
    );
}

#[test]
fn processing() {
    let e = Engine::new().unwrap();
    let bowtie = wkt("POLYGON((0 0, 2 2, 2 0, 0 2, 0 0))");
    check(
        &e,
        &[
            (
                format!("st:ST_GeometryType(st:ST_MakeValid({bowtie}))"),
                Some("ST_MultiPolygon"),
            ),
            (format!("st:ST_Area(st:ST_MakeValid({bowtie}))"), Some("2")),
            (
                format!("st:ST_IsValid(st:ST_MakeValid({bowtie}))"),
                Some("true"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_OffsetCurve({}, 1))",
                    wkt("LINESTRING(0 0,10 0)")
                ),
                Some("LINESTRING(0 1,10 1)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_OffsetCurve({}, -1))",
                    wkt("LINESTRING(0 0,10 0)")
                ),
                Some("LINESTRING(0 -1,10 -1)"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_OffsetCurve({}, 1))",
                    wkt("LINESTRING(0 0,10 0,10 10)")
                ),
                Some("LINESTRING(0 1,9 1,9 10)"),
            ),
            // The outer side of a corner is round, or square when asked (#2392).
            (
                format!(
                    "st:ST_NPoints(st:ST_OffsetCurve({}, -1))",
                    wkt("LINESTRING(0 0,10 0,10 10)")
                ),
                Some("11"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_OffsetCurve({}, -1, 'quad_segs=4 join=mitre'))",
                    wkt("LINESTRING(0 0,10 0,10 10)")
                ),
                Some("LINESTRING(0 -1,11 -1,11 10)"),
            ),
            // No loop where the line turns more sharply than the distance.
            (
                format!(
                    "st:ST_AsText(st:ST_OffsetCurve({}, 2))",
                    wkt("LINESTRING(0 0,10 0,10 1,20 1)")
                ),
                Some(
                    "LINESTRING(0 2,8.277654958642195 2,8.33706077539491 2.1111404660392044,8.585786437626904 2.414213562373095,8.888859533960796 2.6629392246050907,9.23463313526982 2.8477590650225735,9.609819355967744 2.961570560806461,10 3,20 3)",
                ),
            ),
            (
                format!(
                    "st:ST_IsClosed({})",
                    wkt("LINESTRING Z(0 0 0,1 0 0,1 1 0,0 0 5)")
                ),
                Some("false"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_RemoveRepeatedPoints({}, 1))",
                    wkt("MULTIPOINT((0 0),(5 0),(1 0),(6 0),(2 0))")
                ),
                Some("MULTIPOINT((0 0),(5 0),(2 0))"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_LineInterpolatePoints({}, 0.25))",
                    wkt("LINESTRING(0 0,10 0)")
                ),
                Some("MULTIPOINT((2.5 0),(5 0),(7.5 0),(10 0))"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_LineInterpolatePoints({}, 0.25, false))",
                    wkt("LINESTRING(0 0,10 0)")
                ),
                Some("POINT(2.5 0)"),
            ),
            (
                format!(
                    "st:ST_NumGeometries(st:ST_DelaunayTriangles({}))",
                    wkt("MULTIPOINT(0 0,1 0,0 1,1 1)")
                ),
                Some("2"),
            ),
            (
                format!(
                    "st:ST_NumGeometries(st:ST_DelaunayTriangles({}, 0, 1))",
                    wkt("MULTIPOINT(0 0,1 0,0 1,1 1)")
                ),
                Some("5"),
            ),
            (
                format!(
                    "st:ST_NumGeometries(st:ST_VoronoiPolygons({}))",
                    wkt("MULTIPOINT(0 0,2 0,1 2)")
                ),
                Some("3"),
            ),
            (
                format!(
                    "st:ST_NumPoints(st:ST_GeneratePoints({}, 5, 1))",
                    wkt("POLYGON((0 0,10 0,10 10,0 10,0 0))")
                ),
                Some("5"),
            ),
            (
                format!(
                    "st:ST_Area(st:ST_UnaryUnion({}))",
                    wkt("MULTIPOLYGON(((0 0,2 0,2 2,0 2,0 0)),((1 1,3 1,3 3,1 3,1 1)))")
                ),
                Some("7"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_OrientedEnvelope({}))",
                    wkt("MULTIPOINT(0 0,4 0)")
                ),
                Some("LINESTRING(0 0,4 0)"),
            ),
        ],
    );
    close(
        &e,
        &format!(
            "st:ST_Area(st:ST_OrientedEnvelope({}))",
            wkt("POLYGON((0 1,1 0,2 1,1 2,0 1))")
        ),
        2.0,
    );
    close(
        &e,
        &format!(
            "st:ST_X(st:ST_GeometricMedian({}))",
            wkt("MULTIPOINT((0 0), (1 1), (2 2), (200 200))")
        ),
        1.976_155_028_125_5,
    );
    let disc = format!(
        "st:ST_Buffer({}, 10)",
        wkt("<http://www.opengis.net/def/crs/EPSG/0/25833> POINT(0 0)")
    );
    let pieces = format!("st:ST_Subdivide({disc}, 10)");
    assert!(num(&e, &format!("st:ST_NumGeometries({pieces})")) >= 4.0);
    let (whole, split) = (
        num(&e, &format!("st:ST_Area({disc})")),
        num(&e, &format!("st:ST_Area({pieces})")),
    );
    assert!((whole - split).abs() < 1e-6 * whole, "{whole} {split}");
    close(
        &e,
        &format!(
            "st:ST_Area(st:ST_SimplifyPreserveTopology({}, 0.5))",
            wkt("POLYGON((0 0,5 0.1,10 0,10 10,0 10,0 0))")
        ),
        100.0,
    );
}

#[test]
fn overlay() {
    let e = Engine::new().unwrap();
    check(
        &e,
        &[
            (
                format!(
                    "st:ST_AsText(st:ST_Split({}, {}))",
                    wkt("LINESTRING(0 0,10 0)"),
                    wkt("POINT(5 0)")
                ),
                Some("GEOMETRYCOLLECTION(LINESTRING(0 0,5 0),LINESTRING(5 0,10 0))"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Split({}, {}))",
                    wkt("LINESTRING(0 0,10 0,10 10)"),
                    wkt("LINESTRING(5 -1,5 1)")
                ),
                Some("GEOMETRYCOLLECTION(LINESTRING(0 0,5 0),LINESTRING(5 0,10 0,10 10))"),
            ),
            // A polygon by a line; one that doesn't cut it through, or an empty one, leaves it whole.
            (
                format!(
                    "st:ST_NumGeometries(st:ST_Split({}, {}))",
                    wkt("POLYGON((0 0,10 0,10 10,0 10,0 0),(4 4,6 4,6 6,4 6,4 4))"),
                    wkt("MULTILINESTRING((-1 5,11 5),(2 -1,2 11))")
                ),
                Some("4"),
            ),
            (
                format!(
                    "st:ST_Area(st:ST_Split({}, {}))",
                    wkt("POLYGON((0 0,10 0,10 10,0 10,0 0))"),
                    wkt("LINESTRING(-1 5,5 5)")
                ),
                Some("100"),
            ),
            (
                format!(
                    "st:ST_NumGeometries(st:ST_Split({}, {}))",
                    wkt("POLYGON((0 0,10 0,10 10,0 10,0 0))"),
                    wkt("LINESTRING EMPTY")
                ),
                Some("1"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Split({}, {}))",
                    wkt("POLYGON((0 0,10 0,10 10,0 10,0 0))"),
                    wkt("POINT(5 5)")
                ),
                None,
            ),
            // A flat box.
            (
                format!(
                    "st:ST_AsText(st:ST_Envelope({}))",
                    wkt("LINESTRING(3 1,1 1)")
                ),
                Some("LINESTRING(1 1,3 1)"),
            ),
            (
                format!("st:ST_AsText(st:ST_Envelope({}))", wkt("POINT(3 1)")),
                Some("POINT(3 1)"),
            ),
            // Four pieces around a hole.
            (
                format!(
                    "st:ST_NumGeometries(st:ST_Subdivide({}, 5))",
                    wkt("POLYGON((0 0,10 0,10 10,0 10,0 0),(2 2,8 2,8 8,2 8,2 2))")
                ),
                Some("4"),
            ),
            (
                format!(
                    "st:ST_AsText(st:ST_Node({}))",
                    wkt("MULTILINESTRING((0 0,10 10),(0 10,10 0))")
                ),
                Some("MULTILINESTRING((0 0,5 5),(5 5,10 10),(0 10,5 5),(5 5,10 0))"),
            ),
            (
                format!(
                    "st:ST_NumGeometries(st:ST_Node({}))",
                    wkt("MULTILINESTRING((0 0,10 0),(0 0,10 0))")
                ),
                Some("1"),
            ),
        ],
    );
}

#[test]
fn aggregates() {
    let e = Engine::new().unwrap();
    let agg = |f: &str| {
        let q = format!(
            "{PREFIXES} SELECT (st:ST_AsText(st:{f}(?g)) AS ?v) WHERE {{ VALUES ?g {{ {} {} }} }}",
            wkt("POINT(0 0)"),
            wkt("POINT(2 1)")
        );
        let QueryResults::Solutions(mut s) = e.query(&q).unwrap() else {
            panic!()
        };
        match s.next().unwrap().unwrap().get("v") {
            Some(tripletrail::oxigraph::model::Term::Literal(l)) => l.value().to_owned(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(agg("ST_Extent"), "POLYGON((2 0,2 1,0 1,0 0,2 0))");
    assert_eq!(agg("ST_CollectAgg"), "MULTIPOINT((0 0),(2 1))");
    assert_eq!(agg("ST_UnionAgg"), "MULTIPOINT((0 0),(2 1))");
}

/// An aggregate gives what its function of one geometry gives for the collected group, with
/// lines and points dissolved (#2347) and heights kept (#2352).
#[test]
fn aggregates_equal_their_scalar_forms() {
    let e = Engine::new().unwrap();
    let groups: [&[&str]; 6] = [
        &[
            "LINESTRING(0 0,10 0)",
            "LINESTRING(5 0,15 0)",
            "LINESTRING(0 0,10 0)",
        ],
        &["POINT(1 1)", "POINT(1 1)"],
        &["POLYGON((0 0,10 0,10 10,0 10,0 0))", "LINESTRING(5 5,15 5)"],
        &["POINT Z(0 0 1)", "POINT Z(4 0 2)", "POINT Z(0 4 3)"],
        &[
            "LINESTRING Z(0 0 1,10 0 2)",
            "LINESTRING Z(10 0 2,10 10 3)",
            "LINESTRING Z(10 10 3,0 0 1)",
            "LINESTRING Z(5 -5 4,5 0 6)",
        ],
        &[
            "POLYGON Z((0 0 1,4 0 1,4 4 1,0 4 1,0 0 1))",
            "POLYGON Z((4 0 1,8 0 5,8 4 5,4 4 1,4 0 1))",
        ],
    ];
    let one = |select: String| {
        let QueryResults::Solutions(mut s) = e
            .query(&format!(
                "{PREFIXES} PREFIX geof: <http://www.opengis.net/def/function/geosparql/> {select}"
            ))
            .unwrap()
        else {
            panic!()
        };
        match s.next().unwrap().unwrap().get("v") {
            Some(tripletrail::oxigraph::model::Term::Literal(l)) => l.value().to_owned(),
            other => panic!("{select}: {other:?}"),
        }
    };
    let mut unions = Vec::new();
    for group in groups {
        let terms: Vec<String> = group.iter().map(|g| wkt(g)).collect();
        let rows = terms.join(" ");
        let collected = format!("st:ST_Collect({})", terms.join(", "));
        for (aggregate, scalar) in [
            ("geof:aggUnion", "st:ST_UnaryUnion"),
            ("st:ST_UnionAgg", "st:ST_UnaryUnion"),
            ("st:ST_MemUnion", "st:ST_UnaryUnion"),
            ("st:ST_CollectAgg", ""),
            ("geof:aggConvexHull", "geof:convexHull"),
            ("geof:aggConcaveHull", "geof:concaveHull"),
            ("st:ST_PolygonizeAgg", "st:ST_Polygonize"),
        ] {
            let got = one(format!(
                "SELECT ({aggregate}(?g) AS ?v) {{ VALUES ?g {{ {rows} }} }}"
            ));
            let expected = one(format!("SELECT ({scalar}({collected}) AS ?v) {{}}"));
            assert_eq!(got, expected, "{aggregate} of {group:?}");
            if aggregate == "geof:aggUnion" {
                unions.push(got.clone());
            }
            let empty = got.ends_with("EMPTY");
            assert!(
                empty || got.contains(" Z") == group[0].contains(" Z"),
                "{aggregate} of {group:?}: {got}"
            );
        }
        let clusters = one(format!(
            "SELECT (st:ST_ClusterIntersecting(?g) AS ?v) {{ VALUES ?g {{ {rows} }} }}"
        ));
        assert_eq!(
            clusters.contains(" Z"),
            group[0].contains(" Z"),
            "{clusters}"
        );
    }
    assert_eq!(
        unions[..5],
        [
            "MULTILINESTRING((0 0,5 0),(5 0,10 0),(10 0,15 0))",
            "POINT(1 1)",
            "GEOMETRYCOLLECTION(POLYGON((0 10,10 10,10 0,0 0,0 10)),LINESTRING(10 5,15 5))",
            "MULTIPOINT Z((0 0 1),(4 0 2),(0 4 3))",
            "MULTILINESTRING Z((0 0 1,5 0 6),(5 0 6,10 0 2),(10 0 2,10 10 3),(10 10 3,0 0 1),(5 -5 4,5 0 6))",
        ]
    );
}

/// `ST_LineSubstring`, `ST_LineInterpolatePoint` and `ST_LineLocatePoint` measure a
/// `MULTILINESTRING` as one line, its parts in order, a gap adding no length (#787).
#[test]
fn linear_referencing_measures_a_multi_line_as_one_line() {
    let e = Engine::new().unwrap();
    let utm = "<http://www.opengis.net/def/crs/EPSG/0/25832> ";
    let touching = wkt(&format!("{utm}MULTILINESTRING((0 0,10 0),(10 0,20 0))"));
    let gap = wkt("MULTILINESTRING((0 0,10 0),(20 0,30 0))");
    let single = wkt("MULTILINESTRING((0 0,10 0))");
    check(
        &e,
        &[
            // Parts that touch: one line, keeping the vertex where they meet, as a vertex of a
            // line is kept.
            (
                format!("st:ST_LineSubstring({touching}, 0.25, 0.75)"),
                Some("<http://www.opengis.net/def/crs/EPSG/0/25832> LINESTRING(5 0,10 0,15 0)"),
            ),
            (
                format!("st:ST_LineInterpolatePoint({touching}, 0.75)"),
                Some("<http://www.opengis.net/def/crs/EPSG/0/25832> POINT(15 0)"),
            ),
            (
                format!(
                    "str(st:ST_LineLocatePoint({touching}, {}))",
                    wkt(&format!("{utm}POINT(15 3)"))
                ),
                Some("0.75"),
            ),
            // A gap adds no length: the piece across it is a MULTILINESTRING.
            (
                format!("st:ST_LineSubstring({gap}, 0.25, 0.75)"),
                Some("MULTILINESTRING((5 0,10 0),(20 0,25 0))"),
            ),
            (
                format!("st:ST_LineInterpolatePoint({gap}, 0.5)"),
                Some("POINT(10 0)"),
            ),
            (
                format!("st:ST_LineInterpolatePoint({gap}, 0.6)"),
                Some("POINT(22 0)"),
            ),
            (
                format!("str(st:ST_LineLocatePoint({gap}, {}))", wkt("POINT(25 1)")),
                Some("0.75"),
            ),
            // One part: as the line itself.
            (
                format!("st:ST_LineSubstring({single}, 0.25, 0.75)"),
                Some("LINESTRING(2.5 0,7.5 0)"),
            ),
            (
                format!("st:ST_LineInterpolatePoint({single}, 0.5)"),
                Some("POINT(5 0)"),
            ),
            // An empty multi-line, another geometry and fractions out of order stay unbound.
            (
                format!(
                    "st:ST_LineSubstring({}, 0.25, 0.75)",
                    wkt("MULTILINESTRING EMPTY")
                ),
                None,
            ),
            (
                format!(
                    "st:ST_LineInterpolatePoint({}, 0.5)",
                    wkt("POLYGON((0 0,1 0,1 1,0 0))")
                ),
                None,
            ),
            (format!("st:ST_LineSubstring({touching}, 0.75, 0.25)"), None),
        ],
    );
}

/// `ST_SnapToGrid` and `ST_ReducePrecision` move X and Y and keep Z and M, for every member of
/// a collection (#783).
#[test]
fn snapping_keeps_z_and_m() {
    let e = Engine::new().unwrap();
    let utm = "<http://www.opengis.net/def/crs/EPSG/0/25832> ";
    for f in ["ST_SnapToGrid", "ST_ReducePrecision"] {
        check(
            &e,
            &[
                // 2D.
                (
                    format!("st:{f}({}, 0.001)", wkt("LINESTRING(1.12345 2, 3 4.00049)")),
                    Some("LINESTRING(1.123 2,3 4)"),
                ),
                // Z, in a projected CRS and in CRS84.
                (
                    format!(
                        "st:{f}({}, 0.001)",
                        wkt(&format!(
                            "{utm}LINESTRING Z(597000.12345 6643000 1.5, 597100 6643000 2.5)"
                        ))
                    ),
                    Some(
                        "<http://www.opengis.net/def/crs/EPSG/0/25832> \
                         LINESTRING Z(597000.123 6643000 1.5,597100 6643000 2.5)",
                    ),
                ),
                (
                    format!(
                        "st:{f}({}, 0.00000001)",
                        wkt("LINESTRING Z(10.734629822 59.913063647 1.5, \
                             10.736417144 59.913040116 2.5)")
                    ),
                    Some("LINESTRING Z(10.73462982 59.91306365 1.5,10.73641714 59.91304012 2.5)"),
                ),
                // A point and a line in a collection: the point is snapped and keeps its Z.
                (
                    format!(
                        "st:{f}({}, 0.001)",
                        wkt(&format!(
                            "{utm}GEOMETRYCOLLECTION Z(LINESTRING Z(597000 6643000 1, \
                             597100 6643000 2), POINT Z(597000.12345 6643000 3))"
                        ))
                    ),
                    Some(
                        "<http://www.opengis.net/def/crs/EPSG/0/25832> GEOMETRYCOLLECTION Z(\
                         LINESTRING Z(597000 6643000 1,597100 6643000 2),\
                         POINT Z(597000.123 6643000 3))",
                    ),
                ),
                // M, and a repeated point after snapping keeps the first one's ordinates.
                (
                    format!(
                        "st:{f}({}, 0.5)",
                        wkt("LINESTRING ZM(0 0 1 10, 0.1 0 2 20, 2.2 0 3 30)")
                    ),
                    Some("LINESTRING ZM(0 0 1 10,2 0 3 30)"),
                ),
            ],
        );
    }
}

/// `ST_AsTWKB` without a precision keeps degrees to about a metre (#2350).
#[test]
fn twkb_precision() {
    let e = Engine::new().unwrap();
    let brussels = wkt("POINT(4.35 50.85)");
    let lambert = wkt("<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000.4 170000.6)");
    let back = |g: &str, precision: &str| {
        format!("st:ST_AsText(st:ST_GeomFromTWKB(st:ST_AsTWKB({g}{precision})))")
    };
    check(
        &e,
        &[
            (back(&brussels, ""), Some("POINT(4.35 50.85)")),
            (back(&brussels, ", 0"), Some("POINT(4 51)")),
            (back(&brussels, ", 1"), Some("POINT(4.4 50.9)")),
            (back(&lambert, ""), Some("POINT(149000 170001)")),
        ],
    );
}

/// `ST_RemoveRepeatedPoints` keeps both ends of a line, and every line (#2354).
#[test]
fn repeated_points_and_the_ends_of_lines() {
    let e = Engine::new().unwrap();
    let call = |g: &str, tolerance: &str| {
        let g = wkt(g);
        format!("st:ST_AsText(st:ST_RemoveRepeatedPoints({g}{tolerance}))")
    };
    check(
        &e,
        &[
            (
                call("LINESTRING(0 0,1 0)", ", 1.5"),
                Some("LINESTRING(0 0,1 0)"),
            ),
            (
                call("MULTILINESTRING((0 0,1 0),(5 5,9 9))", ", 1.5"),
                Some("MULTILINESTRING((0 0,1 0),(5 5,9 9))"),
            ),
            (
                call("LINESTRING(0 0,1 0,2 0,5 0,5.1 0)", ", 0.5"),
                Some("LINESTRING(0 0,1 0,2 0,5.1 0)"),
            ),
            (
                call("POLYGON((0 0,1 0,1 1,0 1,0 0))", ", 5"),
                Some("POLYGON((0 0,1 1,0 1,0 0))"),
            ),
            (
                call("LINESTRING(1 1,1 1,2 2,2 2)", ""),
                Some("LINESTRING(1 1,2 2)"),
            ),
        ],
    );
    // Whatever the line and the tolerance.
    let mut seed = 5u64;
    let mut random = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % n
    };
    for _ in 0..200 {
        let points: Vec<String> = (0..2 + random(6))
            .map(|_| format!("{} {}", random(8), random(8)))
            .collect();
        let line = wkt(&format!("LINESTRING({})", points.join(",")));
        let thin = format!("st:ST_RemoveRepeatedPoints({line}, {})", random(12));
        for end in ["ST_StartPoint", "ST_EndPoint"] {
            assert_eq!(
                value(&e, &format!("st:{end}({thin})")),
                value(&e, &format!("st:{end}({line})")),
                "{thin}"
            );
        }
    }
}

/// One cell for every point (#2206), also for points on a raster, two points and points in a
/// row; the Hausdorff distance reaches the middle of a segment (#2213).
#[test]
fn voronoi_cells_and_hausdorff_distance() {
    let e = Engine::new().unwrap();
    let raster = "MULTIPOINT((4.0 50.0),(4.0 50.4),(4.1 50.0),(4.1 50.1),(4.1 50.3),(4.2 50.3),\
                  (4.3 50.2),(4.4 50.1),(4.4 50.2),(4.5 50.0))";
    for (points, cells) in [
        (raster, "10"),
        ("MULTIPOINT((0 0),(1 1))", "2"),
        ("MULTIPOINT((4 50),(4.1 50),(4.2 50))", "3"),
        ("MULTIPOINT((4.3 50.2),(4.4 50.1),(4.5 50.0))", "3"),
    ] {
        let call = format!(
            "st:ST_NumGeometries(st:ST_VoronoiPolygons({}))",
            wkt(points)
        );
        assert_eq!(value(&e, &call).as_deref(), Some(cells), "{points}");
    }
    let corners = wkt("MULTIPOINT((4 50),(4.1 50.1),(4 50.1),(4.1 50))");
    let lines = format!("st:ST_VoronoiLines({corners})");
    close(&e, &format!("st:ST_NumGeometries({lines})"), 4.0);
    close(
        &e,
        &format!("st:ST_Length(st:ST_SetSRID({lines}, 25831))"),
        0.4,
    );
    let point = wkt("POINT(1 1)");
    assert_eq!(value(&e, &format!("st:ST_VoronoiPolygons({point})")), None);

    let square = wkt("POLYGON((0 0,100 0,100 50,0 50,0 0))");
    let more = wkt("POLYGON((0 0,50 0,100 0,100 50,0 50,0 0))");
    close(
        &e,
        &format!("st:ST_HausdorffDistance({square}, {more})"),
        0.0,
    );
    let (a, b) = (
        wkt("LINESTRING(130 0,0 0,0 150)"),
        wkt("LINESTRING(10 10,10 150,130 10)"),
    );
    close(
        &e,
        &format!("st:ST_HausdorffDistance({a}, {b})"),
        14.142135623730951,
    );
    close(&e, &format!("st:ST_HausdorffDistance({a}, {b}, 0.5)"), 70.0);
    assert_eq!(
        value(&e, &format!("st:ST_HausdorffDistance({a}, {b}, 0)")),
        None
    );
}
