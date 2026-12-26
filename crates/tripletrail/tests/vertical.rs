//! Geometries with vertices above each other: a mast, a wall (#2346).

use tripletrail::Engine;
use tripletrail::oxigraph::model::Term;
use tripletrail::oxigraph::sparql::QueryResults;

fn value(e: &Engine, expression: &str) -> Option<String> {
    let query = format!(
        "PREFIX st: <http://w3id.org/tripletrail/st#>
         PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         SELECT ({expression} AS ?v) {{}}"
    );
    let Ok(QueryResults::Solutions(mut rows)) = e.query(&query) else {
        return Some("ERR".into());
    };
    match rows.next().unwrap().unwrap().get("v") {
        Some(Term::Literal(l)) => Some(l.value().to_owned()),
        _ => None,
    }
}

const V: &str = "LINESTRING Z(0 0 0,0 0 100)";
const W: &str = "POLYGON Z((2 0 -5,2 4 -5,2 4 5,2 0 5,2 0 -5))";
const F: &str = "POLYGON Z((0 0 0,4 0 0,4 4 0,0 4 0,0 0 0))";
const BOTH: &str =
    "GEOMETRYCOLLECTION Z(LINESTRING Z(10 0 1,13 4 1),POLYGON Z((0 0 0,4 0 0,4 4 0,0 4 0,0 0 0)))";

fn wkt(g: &str) -> String {
    format!("\"{g}\"^^geo:wktLiteral")
}

/// Calls with their answer of PostGIS 3.4.2; `V`, `W` and `F` stand for the geometries above.
fn check(calls: &[(&str, &[&str], &str)]) {
    let e = Engine::new().unwrap();
    for (f, args, expected) in calls {
        let args: Vec<String> = args
            .iter()
            .map(|a| match *a {
                "V" => wkt(V),
                "W" => wkt(W),
                "F" => wkt(F),
                a if a.contains('(') => wkt(a),
                a => a.to_owned(),
            })
            .collect();
        let call = format!("st:{f}({})", args.join(", "));
        let got = value(&e, &call).unwrap_or_else(|| panic!("{call}: no value"));
        match (got.parse::<f64>(), expected.parse::<f64>()) {
            (Ok(a), Ok(b)) => assert!((a - b).abs() < 1e-9, "{call}: {a}, not {b}"),
            _ => assert_eq!(got, *expected, "{call}"),
        }
    }
}

#[test]
fn measures_use_every_height() {
    check(&[
        ("ST_3DLength", &["V"], "100"),
        (
            "ST_3DLength",
            &["LINESTRING Z(0 0 0,0 0 100,3 4 100)"],
            "105",
        ),
        ("ST_3DLength", &["W"], "0"),
        ("ST_3DPerimeter", &["W"], "28"),
        // Lines and polygons in one collection are measured apart.
        ("ST_3DLength", &[BOTH], "5"),
        ("ST_3DPerimeter", &[BOTH], "16"),
        ("ST_3DPerimeter", &["F"], "16"),
        ("ST_3DPerimeter", &["V"], "0"),
        ("ST_3DDistance", &["V", "POINT Z(2 0 50)"], "2"),
        ("ST_3DDistance", &["POINT Z(0 2 2)", "W"], "2"),
        ("ST_3DDistance", &["LINESTRING Z(2 2 -3,2 2 3)", "F"], "0"),
        ("ST_3DDistance", &["V", "W"], "2"),
        ("ST_3DDistance", &["W", "F"], "0"),
        ("ST_3DMaxDistance", &["V", "POINT Z(0 0 0)"], "100"),
        ("ST_3DDWithin", &["POINT Z(0 0 100)", "V", "1"], "true"),
        ("ST_3DDWithin", &["V", "W", "1.9"], "false"),
        ("ST_3DDFullyWithin", &["V", "POINT Z(0 0 0)", "99"], "false"),
        ("ST_3DDFullyWithin", &["V", "POINT Z(0 0 0)", "100"], "true"),
        (
            "ST_3DIntersects",
            &["LINESTRING Z(2 2 -3,2 2 3)", "F"],
            "true",
        ),
        (
            "ST_3DIntersects",
            &["LINESTRING Z(1 2 1,3 2 1)", "W"],
            "true",
        ),
        (
            "ST_3DIntersects",
            &["LINESTRING Z(1 2 6,3 2 6)", "W"],
            "false",
        ),
        // Through a hole of a wall.
        (
            "ST_3DIntersects",
            &[
                "LINESTRING Z(1 2 1,3 2 1)",
                "POLYGON Z((2 0 -5,2 4 -5,2 4 5,2 0 5,2 0 -5),(2 1 0,2 3 0,2 3 2,2 1 2,2 1 0))",
            ],
            "false",
        ),
        (
            "ST_3DClosestPoint",
            &["V", "POINT Z(2 0 50)"],
            "POINT Z(0 0 50)",
        ),
        (
            "ST_3DShortestLine",
            &["V", "POINT Z(2 0 50)"],
            "LINESTRING Z(0 0 50,2 0 50)",
        ),
        (
            "ST_3DShortestLine",
            &["V", "POINT Z(0 0 120)"],
            "LINESTRING Z(0 0 100,0 0 120)",
        ),
        (
            "ST_3DLongestLine",
            &["V", "POINT Z(0 0 0)"],
            "LINESTRING Z(0 0 100,0 0 0)",
        ),
        (
            "ST_3DLineInterpolatePoint",
            &["V", "0.5"],
            "POINT Z(0 0 50)",
        ),
    ]);
}

#[test]
fn rewriting_vertices_keeps_every_height() {
    let bent = "LINESTRING Z(0 0 0,0 0 100,4 0 100)";
    check(&[
        (
            "ST_LocateBetweenElevations",
            &["V", "20", "40"],
            "MULTILINESTRING Z((0 0 20,0 0 40))",
        ),
        (
            "ST_LocateBetweenElevations",
            &["LINESTRING Z(0 0 100,0 0 0)", "20", "40"],
            "MULTILINESTRING Z((0 0 40,0 0 20))",
        ),
        ("ST_Force3D", &["V"], V),
        ("ST_Force3D", &["W"], W),
        ("ST_Reverse", &["V"], "LINESTRING Z(0 0 100,0 0 0)"),
        ("ST_Simplify", &["V", "0.1"], V),
        ("ST_Segmentize", &["V", "1"], V),
        (
            "ST_Segmentize",
            &[bent, "2"],
            "LINESTRING Z(0 0 0,0 0 100,2 0 100,4 0 100)",
        ),
        ("ST_RemoveRepeatedPoints", &["V"], V),
        (
            "ST_RemoveRepeatedPoints",
            &["LINESTRING Z(0 0 0,0 0 0,0 0 9)"],
            "LINESTRING Z(0 0 0,0 0 9)",
        ),
        ("ST_RemoveRepeatedPoints", &["V", "5"], V),
        (
            "ST_RemoveRepeatedPoints",
            &["MULTIPOINT Z((0 0 0),(0 0 1),(0 0 1))"],
            "MULTIPOINT Z((0 0 0),(0 0 1))",
        ),
        (
            "ST_Simplify",
            &["MULTIPOINT Z((0 0 0),(0 0 1),(0 0 2))", "1"],
            "MULTIPOINT Z((0 0 0),(0 0 1),(0 0 2))",
        ),
    ]);
}

#[test]
fn other_functions_keep_every_height() {
    let ring = "LINESTRING Z(2 0 -5,2 4 -5,2 4 5,2 0 5,2 0 -5)";
    let (p, q) = ("POINT Z(0 0 7)", "POINT Z(0 0 9)");
    check(&[
        ("ST_StartPoint", &["V"], "POINT Z(0 0 0)"),
        ("ST_EndPoint", &["V"], "POINT Z(0 0 100)"),
        ("ST_PointN", &["V", "2"], "POINT Z(0 0 100)"),
        ("ST_Points", &["V"], "MULTIPOINT Z((0 0 0),(0 0 100))"),
        ("ST_Multi", &["V"], "MULTILINESTRING Z((0 0 0,0 0 100))"),
        ("ST_SetSRID", &["V", "4326"], V),
        ("ST_ExteriorRing", &["W"], ring),
        ("ST_MakePolygon", &[ring], W),
        ("ST_SnapToGrid", &["V", "1"], V),
        ("ST_ReducePrecision", &["V", "1"], V),
        ("ST_SimplifyVW", &["V", "1"], V),
        ("ST_Collect", &[p, q], "MULTIPOINT Z((0 0 7),(0 0 9))"),
        ("ST_MakeLine", &[p, q], "LINESTRING Z(0 0 7,0 0 9)"),
        (
            "ST_MakeLine",
            &["V", q],
            "LINESTRING Z(0 0 0,0 0 100,0 0 9)",
        ),
        (
            "ST_AddPoint",
            &["V", q],
            "LINESTRING Z(0 0 0,0 0 100,0 0 9)",
        ),
    ]);
    let e = Engine::new().unwrap();
    for (f, expected) in [
        ("ST_MakeLineAgg", "LINESTRING Z(0 0 7,0 0 9)"),
        ("ST_CollectAgg", "MULTIPOINT Z((0 0 7),(0 0 9))"),
    ] {
        let query = format!(
            "PREFIX st: <http://w3id.org/tripletrail/st#>
             PREFIX geo: <http://www.opengis.net/ont/geosparql#>
             SELECT (st:{f}(?g) AS ?v) {{ VALUES ?g {{ {} {} }} }}",
            wkt(p),
            wkt(q)
        );
        let QueryResults::Solutions(mut rows) = e.query(&query).unwrap() else {
            panic!()
        };
        let row = rows.next().unwrap().unwrap();
        let Some(Term::Literal(got)) = row.get("v") else {
            panic!("{f}: no value")
        };
        assert_eq!(got.value(), expected, "{f}");
    }
}
