//! Heights (Z) stay through GeoJSON, GML and KML, and the text forms of PostGIS (#2281). The values
//! are those of PostGIS and of the formats.

use tripletrail::Engine;
use tripletrail::oxigraph::model::Term;
use tripletrail::oxigraph::sparql::QueryResults;

fn value(e: &Engine, expr: &str) -> Option<String> {
    let q = format!(
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
         PREFIX st: <http://w3id.org/tripletrail/st#>
         SELECT ({expr} AS ?v) WHERE {{}}"
    );
    let QueryResults::Solutions(mut s) = e.query(&q).unwrap() else {
        panic!()
    };
    s.next().unwrap().unwrap().get("v").map(|t| match t {
        Term::Literal(l) => l.value().to_owned(),
        other => other.to_string(),
    })
}

fn check(e: &Engine, cases: &[(&str, Option<&str>)]) {
    for (expr, expected) in cases {
        assert_eq!(value(e, expr).as_deref(), *expected, "{expr}");
    }
}

const GML: &str = "http://www.opengis.net/gml/3.2";

#[test]
fn the_formats_are_read_with_heights() {
    let e = Engine::new().unwrap();
    let gml = |body: &str| {
        format!(
            "geof:asWKT('<gml:Point xmlns:gml=\"{GML}\"{body}</gml:pos></gml:Point>'^^geo:gmlLiteral)"
        )
    };
    check(
        &e,
        &[
            (
                r#"geof:asWKT('{"type":"Point","coordinates":[1,2,3]}'^^geo:geoJSONLiteral)"#,
                Some("POINT Z(1 2 3)"),
            ),
            (
                &gml(" srsDimension=\"3\"><gml:pos>1 2 3"),
                Some("POINT Z(1 2 3)"),
            ),
            (&gml("><gml:pos>1 2"), Some("POINT(1 2)")),
            (
                "st:ST_Z('<Point><coordinates>1,2,3</coordinates></Point>'^^geo:kmlLiteral)",
                Some("3"),
            ),
            (
                r#"st:ST_GeomFromGeoJSON('{"type":"LineString","coordinates":[[0,0,1],[2,0,3]]}')"#,
                Some("LINESTRING Z(0 0 1,2 0 3)"),
            ),
            // One position without a height: 2-D, as no height is known for it.
            (
                r#"geof:asWKT('{"type":"LineString","coordinates":[[0,0,1],[2,0]]}'^^geo:geoJSONLiteral)"#,
                Some("LINESTRING(0 0,2 0)"),
            ),
            // A vertical line has two heights at one position.
            (
                r#"geof:asWKT('{"type":"LineString","coordinates":[[0,0,1],[0,0,3]]}'^^geo:geoJSONLiteral)"#,
                Some("LINESTRING Z(0 0 1,0 0 3)"),
            ),
            // Latitude first in GML and in the literal.
            (
                &format!(
                    "geof:asWKT('<gml:LineString xmlns:gml=\"{GML}\" srsDimension=\"3\" \
                     srsName=\"http://www.opengis.net/def/crs/EPSG/0/4326\"><gml:posList>50 4 1 51 \
                     5 2</gml:posList></gml:LineString>'^^geo:gmlLiteral)"
                ),
                Some("<http://www.opengis.net/def/crs/EPSG/0/4326> LINESTRING Z(50 4 1,51 5 2)"),
            ),
        ],
    );
}

#[test]
fn the_formats_are_written_with_heights() {
    let e = Engine::new().unwrap();
    check(
        &e,
        &[
            (
                r#"geof:asGeoJSON("POINT Z (1 2 3)"^^geo:wktLiteral)"#,
                Some(r#"{"type":"Point","coordinates":[1,2,3]}"#),
            ),
            // RFC 7946 has no M.
            (
                r#"geof:asGeoJSON("POINT ZM (1 2 3 4)"^^geo:wktLiteral)"#,
                Some(r#"{"type":"Point","coordinates":[1,2,3]}"#),
            ),
            (
                r#"geof:asGeoJSON("POINT M (1 2 3)"^^geo:wktLiteral)"#,
                Some(r#"{"type":"Point","coordinates":[1,2]}"#),
            ),
            (
                r#"st:ST_AsKML("LINESTRING Z (0 0 1,2 0 3)"^^geo:wktLiteral)"#,
                Some("<LineString><coordinates>0,0,1 2,0,3</coordinates></LineString>"),
            ),
        ],
    );
    let gml = value(&e, r#"st:ST_AsGML("POINT Z (1 2 3)"^^geo:wktLiteral)"#).unwrap();
    assert!(
        gml.contains(r#"<gml:pos srsDimension="3">1 2 3</gml:pos>"#),
        "{gml}"
    );
    // There and back, in each format.
    for wkt in [
        "POINT Z(4 50 7.5)",
        "LINESTRING Z(0 0 1,2 0 3)",
        "LINESTRING Z(0 0 1,0 0 3)",
        "POLYGON Z((0 0 1,4 0 2,4 4 3,0 0 1),(1 0.5 9,2 0.5 8,2 1 7,1 0.5 9))",
        "MULTIPOINT Z((0 0 1),(1 1 2))",
        "MULTILINESTRING Z((0 0 1,1 1 2),(2 2 3,3 3 4))",
        "MULTIPOLYGON Z(((0 0 1,4 0 2,4 4 3,0 0 1)),((9 9 1,10 9 2,10 10 3,9 9 1)))",
        "GEOMETRYCOLLECTION Z(POINT Z(0 0 1),LINESTRING Z(1 1 2,2 2 3))",
        "POLYGON((0 0,4 0,4 4,0 0))",
    ] {
        for format in ["asGeoJSON", "asGML", "asKML"] {
            let there = format!("geof:asWKT(geof:{format}('{wkt}'^^geo:wktLiteral))");
            assert_eq!(value(&e, &there).as_deref(), Some(wkt), "{format}");
        }
    }
}

#[test]
fn the_text_forms_have_every_ordinate() {
    let e = Engine::new().unwrap();
    check(
        &e,
        &[
            (
                r#"st:ST_AsText("POINT Z (1 2 3)"^^geo:wktLiteral)"#,
                Some("POINT Z (1 2 3)"),
            ),
            (
                r#"st:ST_AsText("LINESTRING M (0 0 1,1 1 2)"^^geo:wktLiteral)"#,
                Some("LINESTRING M (0 0 1,1 1 2)"),
            ),
            (
                r#"st:ST_AsText("POINT(1 2)"^^geo:wktLiteral)"#,
                Some("POINT(1 2)"),
            ),
            (
                r#"st:ST_AsEWKT("POINT Z (1 2 3)"^^geo:wktLiteral)"#,
                Some("SRID=4326;POINT(1 2 3)"),
            ),
            (
                r#"st:ST_AsEWKT("POINT M (1 2 3)"^^geo:wktLiteral)"#,
                Some("SRID=4326;POINTM(1 2 3)"),
            ),
            (
                r#"st:ST_AsEWKT("POINT ZM (1 2 3 4)"^^geo:wktLiteral)"#,
                Some("SRID=4326;POINT(1 2 3 4)"),
            ),
        ],
    );
    let rd = "<http://www.opengis.net/def/crs/EPSG/0/28992>";
    for (text, wkt) in [
        ("POINT(1 2 3)", "POINT Z(1 2 3)"),
        ("POINT Z (1 2 3)", "POINT Z(1 2 3)"),
        ("POINTZ(1 2 3)", "POINT Z(1 2 3)"),
        ("POINTM(1 2 3)", "POINT M(1 2 3)"),
        ("POINT(1 2 3 4)", "POINT ZM(1 2 3 4)"),
        ("POINT(1 2)", "POINT(1 2)"),
        (
            "MULTIPOLYGON(((0 0 1,4 0 1,4 4 1,0 0 1)))",
            "MULTIPOLYGON Z(((0 0 1,4 0 1,4 4 1,0 0 1)))",
        ),
        (
            "GEOMETRYCOLLECTION(POINT(0 0 1),LINESTRING(1 1 2,2 2 3))",
            "GEOMETRYCOLLECTION Z(POINT Z(0 0 1),LINESTRING Z(1 1 2,2 2 3))",
        ),
    ] {
        let read = format!("st:ST_GeomFromEWKT('SRID=28992;{text}')");
        assert_eq!(value(&e, &read), Some(format!("{rd} {wkt}")), "{text}");
    }
}
