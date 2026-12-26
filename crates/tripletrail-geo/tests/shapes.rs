//! The `st:` functions on shapes that have little to them (empty, flat, doubled back, touching),
//! as PostGIS 3.4 answers them.

use oxigraph::model::{Literal, NamedNode, Term};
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

/// The text of `st:NAME(args)`: arguments that are numbers are numbers, and the others WKT.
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
