//! Every `st:` function of two or more geometries gives no value for two coordinate systems,
//! and says so (#1763, #2011). The test finds the functions in the function table itself, by
//! calling each with many lists of arguments, so that a new one is covered without being named.

use oxigraph::model::{Literal, NamedNode, Term};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tripletrail_geo::{MixedCrs, ST, function_table, noting_mixed_crs};

const RD: &str = "<http://www.opengis.net/def/crs/EPSG/0/28992> ";

fn wkt(text: &str) -> Term {
    let datatype = NamedNode::new_unchecked("http://www.opengis.net/ont/geosparql#wktLiteral");
    Literal::new_typed_literal(text, datatype).into()
}

/// Geometries of every kind that some function asks for.
const SHAPES: &[&str] = &[
    "POINT(5 52)",
    "POINT(1 1)",
    "LINESTRING(0 0,4 0,4 4)",
    "LINESTRING(0 4,4 0)",
    "LINESTRING(0 0,4 0,4 4,0 4,0 0)",
    "POLYGON((0 0,4 0,4 4,0 4,0 0))",
    "POLYGON((1 1,3 1,3 3,1 3,1 1))",
    "MULTIPOINT((0 0),(4 0),(4 4),(0 3))",
    "MULTILINESTRING((0 0,4 0),(4 0,4 4))",
    "MULTIPOLYGON(((0 0,2 0,2 2,0 2,0 0)),((3 3,4 3,4 4,3 4,3 3)))",
    "POINT Z(1 1 1)",
    "LINESTRING Z(0 0 0,4 0 1,4 4 2)",
    "POLYGON Z((0 0 0,4 0 0,4 4 0,0 4 0,0 0 0))",
    "LINESTRING M(0 0 0,4 0 10)",
    "LINESTRING M(0 4 0,4 0 10)",
];

/// What stands beside the geometries in an argument list.
fn others() -> Vec<Vec<Term>> {
    let n = |v: i64| Term::from(Literal::from(v));
    let d = |v: f64| Term::from(Literal::from(v));
    let s = |v: &str| Term::from(Literal::from(v));
    vec![
        vec![],
        vec![n(1)],
        vec![d(0.5)],
        vec![Literal::from(true).into()],
        vec![s("T********")],
        vec![s("quad_segs=2")],
        vec![n(1), n(1)],
        vec![d(0.5), d(0.5)],
        vec![n(4), n(4), n(0)],
    ]
}

/// Two or three geometries with the other arguments after, between and before them.
fn argument_lists(a: &Term, b: &Term) -> Vec<Vec<Term>> {
    let mut out = Vec::new();
    for o in others() {
        out.push([&[a.clone(), b.clone()], &*o].concat());
        out.push([&[a.clone(), b.clone(), b.clone()], &*o].concat());
        out.push([&[a.clone(), a.clone(), b.clone()], &*o].concat());
        if !o.is_empty() {
            out.push([std::slice::from_ref(a), &*o, std::slice::from_ref(b)].concat());
            out.push([&*o, &[a.clone(), b.clone()]].concat());
        }
    }
    out
}

#[test]
fn every_function_of_two_geometries_refuses_two_systems() {
    let mut found = BTreeSet::new();
    let mut wrong: BTreeMap<String, String> = BTreeMap::new();
    for (name, f) in function_table() {
        let Some(local) = name.as_str().strip_prefix(ST) else {
            continue;
        };
        // It moves the geometry into the coordinate system of the tile's bounds (#871).
        if local == "ST_AsMVTGeom" {
            continue;
        }
        // One call takes a tenth of a second, so a few shapes for this one.
        let shapes = match local {
            "ST_LargestEmptyCircle" => &SHAPES[4..7],
            _ => SHAPES,
        };
        for one in shapes {
            // Values per form of argument list: a few second shapes each are enough, and quick.
            let mut values: BTreeMap<usize, u32> = BTreeMap::new();
            for two in shapes {
                let first = wkt(&format!("{RD}{one}"));
                let same = argument_lists(&first, &wkt(&format!("{RD}{two}")));
                let mixed = argument_lists(&first, &wkt(two));
                // An argument the function doesn't read as a geometry is ignored, or a wrong
                // number: the value is then the same with a word there. But the heights of any
                // argument reach the result, so for those a value is enough.
                let heights = [one, two]
                    .iter()
                    .any(|w| w.contains(" Z(") || w.contains(" M("));
                let word = argument_lists(&first, &Literal::from("none").into());
                for (form, ((same, mixed), word)) in same.iter().zip(&mixed).zip(&word).enumerate()
                {
                    // The second point of ST_Scale(geometry, point) holds factors, not a place.
                    if local == "ST_Scale" && form == 0 {
                        continue;
                    }
                    let done = values.entry(form).or_default();
                    if *done >= 3 {
                        continue;
                    }
                    let Some(value) = f(same) else { continue };
                    *done += 1;
                    if f(word).is_some_and(|w| heights || w == value) {
                        continue;
                    }
                    found.insert(local.to_owned());
                    let notes = Arc::new(MixedCrs::default());
                    let value = noting_mixed_crs(Some(Arc::clone(&notes)), || f(mixed));
                    if value.is_some() || !notes.any() {
                        wrong.entry(local.to_owned()).or_insert_with(|| {
                            let texts: Vec<_> = mixed.iter().map(ToString::to_string).collect();
                            format!("{texts:?} gives {value:?}, noted: {}", notes.any())
                        });
                    }
                }
            }
        }
    }
    // The ones #2011 is about, and that the test does find functions.
    for name in [
        "ST_LineLocatePoint",
        "ST_SetPoint",
        "ST_LargestEmptyCircle",
        "ST_Rotate",
        "ST_Scale",
    ] {
        assert!(found.contains(name), "{name} is not in {found:?}");
    }
    assert!(
        found.len() > 70,
        "only {} functions: {found:?}",
        found.len()
    );
    assert!(wrong.is_empty(), "{} functions: {wrong:#?}", wrong.len());
}
