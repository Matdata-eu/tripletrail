//! The `st:` functions on shapes that have little to them (empty, flat, doubled back, touching),
//! as PostGIS 3.4 answers them. The first two tests find the functions in the function table, so
//! that a new one is covered without being named.

use oxigraph::model::{Literal, NamedNode, Term};
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use tripletrail_geo::{ST, function_table};

fn wkt(text: &str) -> Term {
    let datatype = NamedNode::new_unchecked("http://www.opengis.net/ont/geosparql#wktLiteral");
    Literal::new_typed_literal(text, datatype).into()
}

fn arguments(args: &[&str]) -> Vec<Term> {
    let one = |a: &&str| match a.parse::<f64>() {
        Ok(number) => Literal::from(number).into(),
        Err(_) => wkt(a),
    };
    args.iter().map(one).collect()
}

/// The text of `st:NAME(args)`: arguments that are numbers are numbers, those of two letters
/// text, and the others WKT.
fn st(name: &str, args: &[&str]) -> String {
    let (_, f) = function_table()
        .into_iter()
        .find(|(n, _)| n.as_str().strip_prefix(ST) == Some(name))
        .unwrap_or_else(|| panic!("no function {name}"));
    match f(&arguments(args)) {
        Some(Term::Literal(l)) => {
            let text = l.value();
            let wkt = text.strip_prefix('<').and_then(|t| t.split_once("> "));
            wkt.map_or(text, |(_, wkt)| wkt).to_owned()
        }
        other => format!("{other:?}"),
    }
}

/// What `check` has to say about every function with every list of [`with_each`], on all cores.
fn complaints(
    shapes: &[&str],
    check: impl Fn(&dyn Fn(&[Term]) -> Option<Term>, &[Term]) -> Option<String> + Sync,
) -> BTreeSet<String> {
    let functions: Vec<_> = function_table().into_iter().collect();
    let (next, found) = (AtomicUsize::new(0), Mutex::new(BTreeSet::new()));
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(2, usize::from) {
            scope.spawn(|| {
                while let Some((name, f)) = functions.get(next.fetch_add(1, Ordering::Relaxed)) {
                    with_each(shapes, |args| {
                        if let Some(complaint) = check(&|args| f(args), args) {
                            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
                            let text = format!("{name} of {args:?}{complaint}");
                            found.lock().expect("no panics here").insert(text);
                        }
                    });
                }
            });
        }
    });
    found.into_inner().expect("no panics here")
}

/// `f` of every list of one to three arguments with one of `shapes` at each place and an
/// ordinary geometry or a number at the others.
fn with_each(shapes: &[&str], mut f: impl FnMut(&[Term])) {
    let ordinary = arguments(&["POLYGON((0 0,4 0,4 4,0 0))", "LINESTRING(0 0,4 4)", "1"]);
    for shape in shapes {
        let shape = wkt(shape);
        f(std::slice::from_ref(&shape));
        f(&[shape.clone(), shape.clone()]);
        for a in &ordinary {
            f(&[shape.clone(), a.clone()]);
            f(&[a.clone(), shape.clone()]);
            for b in &ordinary {
                f(&[shape.clone(), a.clone(), b.clone()]);
                f(&[a.clone(), shape.clone(), b.clone()]);
                f(&[a.clone(), b.clone(), shape.clone()]);
            }
        }
    }
}

#[test]
fn no_function_panics_on_an_empty_geometry() {
    let empty = [
        "POINT EMPTY",
        "LINESTRING EMPTY",
        "POLYGON EMPTY",
        "MULTIPOINT EMPTY",
        "MULTILINESTRING EMPTY",
        "MULTIPOLYGON EMPTY",
        "GEOMETRYCOLLECTION EMPTY",
        "GEOMETRYCOLLECTION(POLYGON EMPTY,POINT(1 1))",
        "MULTILINESTRING(EMPTY,(0 0,1 1))",
        "POLYGON Z EMPTY",
    ];
    let wrong = complaints(&empty, |f, args| {
        let result = catch_unwind(AssertUnwindSafe(|| f(args)));
        result.is_err().then(String::new)
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The rings of the polygons in a WKT text that have fewer than four points: other programs
/// refuse the whole geometry for one.
fn short_rings(text: &str) -> usize {
    let mut found = 0;
    for part in text.split("POLYGON").skip(1) {
        let areas = part.split(|c: char| c.is_ascii_alphabetic()).next();
        for ring in areas.unwrap_or("").split('(').filter(|r| r.contains(')')) {
            let points = ring.split(')').next().unwrap_or("").split(',').count();
            found += usize::from(points < 4);
        }
    }
    found
}

#[test]
fn no_function_writes_a_ring_of_fewer_than_four_points() {
    assert_eq!(
        short_rings("MULTIPOLYGON(((0 0,1 1,0 0)),((0 0,1 0,1 1,0 0)))"),
        1
    );
    let shapes = [
        "POINT(1 1)",
        "MULTIPOINT((1 1),(1 1))",
        "MULTIPOINT((0 0),(3 3))",
        "LINESTRING(0 0,1 1,3 3)",
        "LINESTRING(0 0,4 0,2 0)",
        "LINESTRING(0 0,2 0,2 2)",
        "MULTILINESTRING((0 0,1 0),(2 0,3 0))",
        "POLYGON((0 0,2 0,2 2,0 2,0 0))",
        "POLYGON((0 0,1 0,1 1,0 0))",
        "POLYGON((0 0,9 0,9 9,0 9,0 0),(1 1,2 1,2 2,1 1))",
        "GEOMETRYCOLLECTION(POLYGON((0 0,1 0,1 1,0 0)),POINT(3 3))",
    ];
    let wrong = complaints(&shapes, |f, args| match f(args) {
        Some(Term::Literal(l)) if short_rings(l.value()) > 0 => Some(format!(": {}", l.value())),
        _ => None,
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn hulls_of_flat_geometries_are_points_and_lines() {
    for hull in ["ST_ConvexHull", "ST_ConcaveHull"] {
        assert_eq!(
            st(
                hull,
                &["MULTIPOINT(1 1,1 1)", "0.5"][..1 + usize::from(hull == "ST_ConcaveHull")]
            ),
            "POINT(1 1)"
        );
    }
    assert_eq!(
        st("ST_ConvexHull", &["LINESTRING(0 0,1 1,3 3)"]),
        "LINESTRING(0 0,3 3)"
    );
    assert_eq!(
        st("ST_ConcaveHull", &["LINESTRING(0 0,1 1,3 3)", "0.5"]),
        "LINESTRING(0 0,3 3)"
    );
    assert_eq!(
        st("ST_ConvexHull", &["LINESTRING EMPTY"]),
        "LINESTRING EMPTY"
    );
}

#[test]
fn simplified_polygons_keep_four_points() {
    let square = "POLYGON((0 0,2 0,2 2,0 2,0 0))";
    assert_eq!(st("ST_SimplifyVW", &[square, "2"]), square);
    assert_eq!(
        st("ST_SimplifyVW", &[square, "100"]),
        "POLYGON((0 0,2 2,0 2,0 0))"
    );
    let holed = "POLYGON((0 0,10 0,10 10,0 10,0 0),(1 1,2 1,2 2,1 1))";
    assert_eq!(
        st("ST_SimplifyVW", &[holed, "2"]),
        "POLYGON((0 0,10 0,10 10,0 10,0 0))"
    );
    let line = "GEOMETRYCOLLECTION(LINESTRING(0 0,1 0.1,2 0))";
    assert_eq!(
        st("ST_SimplifyVW", &[line, "2"]),
        "GEOMETRYCOLLECTION(LINESTRING(0 0,2 0))"
    );
}

#[test]
fn a_line_that_runs_back_over_itself_counts_once() {
    let back = "LINESTRING(0 0,4 0,2 0)";
    let cut = "MULTILINESTRING((0 0,2 0),(2 0,4 0))";
    assert_eq!(st("ST_Node", &[back]), cut);
    assert_eq!(st("ST_UnaryUnion", &[back]), cut);
    let line = "LINESTRING(0 0,4 0)";
    let forward = format!("GEOMETRYCOLLECTION({cut},MULTILINESTRING EMPTY)");
    assert_eq!(st("ST_SharedPaths", &[back, line]), forward);
    assert_eq!(st("ST_SharedPaths", &[line, back]), forward);
    assert_eq!(
        st("ST_SharedPaths", &[back, "LINESTRING(4 0,0 0)"]),
        format!("GEOMETRYCOLLECTION(MULTILINESTRING EMPTY,{cut})")
    );
    let wrapped = st("ST_WrapX", &[back, "3", "10"]);
    assert_eq!(st("ST_Length", &[&wrapped]), "4");
}

#[test]
fn a_hole_that_touches_the_outer_ring_stays_a_hole() {
    for hole in ["(0 5,3 3,3 7,0 5)", "(0 5,3 7,3 3,0 5)"] {
        let area = st(
            "ST_BuildArea",
            &[&format!("POLYGON((0 0,10 0,10 10,0 10,0 0),{hole})")],
        );
        assert_eq!(st("ST_Area", &[&area]), "94", "{area}");
    }
    // Two that touch the ring and each other.
    let area = st(
        "ST_BuildArea",
        &["MULTILINESTRING((0 0,10 0,10 10,0 10,0 0),(0 5,3 3,3 7,0 5),(3 3,5 2,5 4,3 3))"],
    );
    assert_eq!(st("ST_Area", &[&area]), "92", "{area}");
}

#[test]
fn the_largest_empty_circle_is_found_in_the_hull() {
    for (shape, radius) in [
        ("LINESTRING(0 0,2 0,2 2,5 2)", 1.2),
        ("POLYGON((0 0,6 0,6 2,2 2,2 6,0 6,0 0))", 2.0),
        ("MULTILINESTRING((0 0,2 0),(2 0,4 0),(1 1,1 5))", 1.87),
        ("MULTIPOINT((0 0),(4 0),(4 4))", 2.83),
    ] {
        let centre = st("ST_LargestEmptyCircle", &[shape, "0.01"]);
        let found: f64 = st("ST_Distance", &[shape, &centre]).parse().expect(&centre);
        assert!((found - radius).abs() < 0.011, "{shape}: {centre} {found}");
    }
}

#[test]
fn simple_and_valid_as_postgis_has_them() {
    for (shape, simple, valid) in [
        ("MULTILINESTRING((0 0,2 0),(1 0,1 1))", "false", "true"),
        (
            "MULTILINESTRING((0 0,2 0),(2 0,2 1),(2 0,3 0))",
            "true",
            "true",
        ),
        (
            "MULTILINESTRING((0 0,1 0,1 1,0 0),(0 0,-1 -1))",
            "false",
            "true",
        ),
        (
            "MULTIPOLYGON(((0 0,1 0,1 1,0 1,0 0)),((1 0,2 0,2 1,1 1,1 0)))",
            "true",
            "false",
        ),
        ("POLYGON((0 0,2 2,2 0,0 2,0 0))", "false", "false"),
        ("POLYGON((0 0,1 0,2 0,0 0))", "false", "false"),
        ("MULTIPOLYGON(((0 0,1 0,2 0,0 0)))", "false", "false"),
        ("LINESTRING(0 0,4 0,2 0)", "false", "true"),
        ("LINESTRING(0 0,0 0,1 0,1 1,0 0)", "true", "true"),
        ("LINESTRING(0 0,2 2,2 0,0 2)", "false", "true"),
        ("LINESTRING EMPTY", "true", "true"),
    ] {
        assert_eq!(st("ST_IsSimple", &[shape]), simple, "{shape}");
        assert_eq!(st("ST_IsValid", &[shape]), valid, "{shape}");
        let reason = st("ST_IsValidReason", &[shape]);
        assert_eq!(
            reason == "Valid Geometry",
            valid == "true",
            "{shape}: {reason}"
        );
    }
}

#[test]
fn an_end_that_two_lines_share_is_no_boundary() {
    let ring = "MULTILINESTRING((0 0,1 0,1 1),(1 1,0 1,0 0))";
    assert_eq!(st("ST_Relate", &[ring, "POINT(5 5)"]), "FF1FFF0F2");
    assert_eq!(st("ST_Relate", &["POINT(5 5)", ring]), "FF0FFF1F2");
    let far = "MULTILINESTRING((9 9,8 9),(8 9,9 8),(9 8,9 9))";
    assert_eq!(st("ST_Relate", &[ring, far]), "FF1FFF1F2");
    let open = "MULTILINESTRING((0 0,1 0),(1 0,1 1))";
    assert_eq!(st("ST_Relate", &[open, "POINT(5 5)"]), "FF1FF00F2");
}

#[test]
fn an_empty_geometry_snaps_to_itself() {
    let to = "LINESTRING(0 0,1 1)";
    for empty in ["POLYGON EMPTY", "LINESTRING EMPTY"] {
        assert_eq!(st("ST_Snap", &[empty, to, "1"]), empty);
    }
}

/// The functions of one geometry that give nothing for some types: they ask for something that
/// only the other types have. `docs/spatial.md` says so too.
const ONLY_SOME_TYPES: &str = "
    ST_X ST_Y ST_AsLatLonText
    ST_EndPoint ST_IsRing ST_LineExtend ST_PointN ST_RemovePoint ST_AsEncodedPolyline ST_NumCurves
    ST_OffsetCurve ST_Node
    ST_ExteriorRing ST_NumInteriorRing ST_NumInteriorRings ST_Orientation
    ST_ApproximateMedialAxis ST_StraightSkeleton ST_GeneratePoints
    ST_LineFromMultiPoint ST_GeometryN ST_H3Cells ST_MinimumClearance
    ST_VoronoiLines ST_VoronoiPolygons
    ST_PointFromText ST_LineFromText ST_PolygonFromText ST_MPointFromText ST_MLineFromText
    ST_MPolyFromText ST_GeomCollFromText
    ST_Box2dFromGeoHash ST_GeomFromGeoHash ST_PointFromGeoHash";

#[test]
fn functions_of_one_geometry_take_every_type() {
    let shapes = [
        "POINT(1 1)",
        "LINESTRING(0 0,4 0,4 4)",
        "POLYGON((0 0,4 0,4 4,0 0),(2 1,3 1,3 2,2 1))",
        "MULTIPOINT((1 1),(2 5))",
        "MULTILINESTRING((0 0,1 1),(2 2,3 5))",
        "MULTIPOLYGON(((0 0,4 0,4 4,0 0)),((9 9,10 9,10 10,9 9)))",
        "GEOMETRYCOLLECTION(LINESTRING(0 0,1 1,2 0),POINT(1 2),POLYGON((0 0,4 0,4 4,0 0)))",
    ];
    let known: BTreeSet<&str> = ONLY_SOME_TYPES.split_whitespace().collect();
    let mut wrong = BTreeSet::new();
    for (name, f) in function_table() {
        let Some(name) = name.as_str().strip_prefix(ST) else {
            continue;
        };
        for beside in [None, Some(2)] {
            let value = |shape: &str| {
                let number = beside.map(|n: i64| Literal::from(n).into());
                f(&std::iter::once(wkt(shape))
                    .chain(number)
                    .collect::<Vec<_>>())
            };
            let without: Vec<&str> = shapes.into_iter().filter(|s| value(s).is_none()).collect();
            if !without.is_empty() && without.len() < shapes.len() && !known.contains(name) {
                wrong.insert(format!("{name} (second argument: {beside:?}) {without:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "no value for some types: {wrong:#?}");
}

#[test]
fn the_types_that_postgis_takes() {
    let polygon = "POLYGON((0 0,4 0,4 4,0 0),(2 1,3 1,3 2,2 1))";
    let mixed = "GEOMETRYCOLLECTION(LINESTRING(0 0,1 1,2 0),POINT(1 2),POLYGON((0 0,4 0,4 4,0 0)))";
    let line = "LINESTRING(0 1,2 3)";
    let measured = "LINESTRING ZM(0 1 5 7,2 3 6 8)";
    let high = "LINESTRING Z(1 1 5,2 3 6)";
    for (name, args, expected) in [
        ("ST_Reverse", &["POINT(1 1)"][..], "POINT(1 1)"),
        (
            "ST_Reverse",
            &[polygon],
            "POLYGON((0 0,4 4,4 0,0 0),(2 1,3 2,3 1,2 1))",
        ),
        (
            "ST_Reverse",
            &[mixed],
            "GEOMETRYCOLLECTION(LINESTRING(2 0,1 1,0 0),POINT(1 2),POLYGON((0 0,4 4,4 0,0 0)))",
        ),
        (
            "ST_ClosestPoint",
            &["LINESTRING(5 0,5 5)", polygon],
            "POINT(5 0)",
        ),
        (
            "ST_ClosestPoint",
            &["LINESTRING(0 0,5 5)", "LINESTRING(0 5,5 0)"],
            "POINT(2.5 2.5)",
        ),
        (
            "ST_ShortestLine",
            &["LINESTRING(0 0,5 5)", "LINESTRING(0 5,5 0)"],
            "LINESTRING(2.5 2.5,2.5 2.5)",
        ),
        ("ST_FrechetDistance", &["POINT(1 1)", "POINT(4 5)"], "5"),
        (
            "ST_FrechetDistance",
            &["POINT(0 5)", "MULTILINESTRING((0 0,1 1),(2 2,3 3))"],
            "5",
        ),
        ("ST_FrechetDistance", &["POINT EMPTY", line], "None"),
        (
            "ST_ClipByBox2D",
            &["POINT(1 1)", "LINESTRING(0 0,1 2)"],
            "POINT(1 1)",
        ),
        (
            "ST_ClipByBox2D",
            &["POINT(5 5)", "LINESTRING(0 0,1 2)"],
            "MULTIPOINT EMPTY",
        ),
        (
            "ST_ClipByBox2D",
            &["MULTIPOINT((1 1),(5 5))", "LINESTRING(0 0,2 2)"],
            "MULTIPOINT((1 1))",
        ),
        (
            "ST_CollectionExtract",
            &[mixed],
            "MULTIPOLYGON(((0 0,4 0,4 4,0 0)))",
        ),
        (
            "ST_CollectionExtract",
            &["GEOMETRYCOLLECTION(POINT(1 2))"],
            "MULTIPOINT((1 2))",
        ),
        ("ST_CollectionExtract", &[line], line),
        ("ST_SwapOrdinates", &[line], "LINESTRING(1 0,3 2)"),
        ("ST_SwapOrdinates", &[line, "xy"], "LINESTRING(1 0,3 2)"),
        ("ST_SwapOrdinates", &[line, "xz"], "None"),
        (
            "ST_SwapOrdinates",
            &[measured, "xy"],
            "LINESTRING ZM(1 0 5 7,3 2 6 8)",
        ),
        (
            "ST_SwapOrdinates",
            &[measured, "xm"],
            "LINESTRING ZM(7 1 5 0,8 3 6 2)",
        ),
        (
            "ST_SwapOrdinates",
            &[measured, "yz"],
            "LINESTRING ZM(0 5 1 7,2 6 3 8)",
        ),
        ("ST_Scale", &[high, "2", "3"], "LINESTRING Z(2 3 5,4 9 6)"),
        (
            "ST_Scale",
            &[high, "2", "3", "4"],
            "LINESTRING Z(2 3 20,4 9 24)",
        ),
        (
            "ST_Scale",
            &[high, "POINT(2 3)"],
            "LINESTRING Z(2 3 5,4 9 6)",
        ),
        (
            "ST_Scale",
            &[high, "POINT(2 3)", "POINT(1 1)"],
            "LINESTRING Z(1 1 5,3 7 6)",
        ),
        (
            "ST_Scale",
            &[high, "POINT Z(2 3 4)", "POINT Z(1 1 1)"],
            "LINESTRING Z(1 1 17,3 7 21)",
        ),
        (
            "ST_Translate",
            &[high, "1", "2"],
            "LINESTRING Z(2 3 5,3 5 6)",
        ),
        (
            "ST_Translate",
            &[high, "1", "2", "3"],
            "LINESTRING Z(2 3 8,3 5 9)",
        ),
        ("ST_FilterByM", &[polygon, "2"], polygon),
        (
            "ST_MaximumInscribedCircle",
            &["LINESTRING(0 0,2 0,2 2,0 2)"],
            "POINT(1 1)",
        ),
        (
            "ST_LargestEmptyCircle",
            &["POLYGON((0 0,4 0,4 4,0 4,0 0))"],
            "POINT(2 2)",
        ),
        ("ST_StartPoint", &[polygon], "POINT(0 0)"),
        ("ST_IsValid", &["POINT(nan 1)"], "false"),
        ("ST_IsValid", &["LINESTRING(0 0,1 nan)"], "false"),
        ("ST_IsValid", &["POINT Z(0 0 nan)"], "true"),
        ("ST_IsValid", &["no geometry"], "None"),
        ("ST_IsValidReason", &["POINT(nan 1)"], "Invalid Coordinate"),
        (
            "ST_ChaikinSmoothing",
            &["GEOMETRYCOLLECTION(LINESTRING(0 0,4 4,8 0),POINT(1 2))"],
            "GEOMETRYCOLLECTION(LINESTRING(0 0,3 3,5 3,8 0),POINT(1 2))",
        ),
        (
            "ST_ChaikinSmoothing",
            &["LINESTRING(0 0,4 4,8 0)", "2"],
            "LINESTRING(0 0,2.25 2.25,3.5 3,4.5 3,5.75 2.25,8 0)",
        ),
        (
            "ST_ChaikinSmoothing",
            &["POLYGON((0 0,8 0,8 8,0 8,0 0))"],
            "POLYGON((2 0,6 0,8 2,8 6,6 8,2 8,0 6,0 2,2 0))",
        ),
    ] {
        assert_eq!(st(name, args), expected, "{name} {args:?}");
    }
}
