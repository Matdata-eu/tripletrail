//! How many arguments the built-in `st:`, `geof:` and `tt:` functions take (#2242). A call with
//! another number has no value, which looks like missing data in the answer, so the log says it.

use std::collections::HashMap;
use std::sync::LazyLock;

/// Lines with the numbers of arguments (`2`, `1-2`, `7 13`, `1+`), each with the names of the
/// functions that take them on the indented lines below it.
const TABLE: &str = include_str!("argument_counts.txt");

const PREFIXES: [(&str, &str); 3] = [
    ("st:", "http://w3id.org/tripletrail/st#"),
    ("geof:", "http://www.opengis.net/def/function/geosparql/"),
    ("tt:", "http://w3id.org/tripletrail/fn#"),
];

/// Each function's name with its prefix, by its IRI, and the numbers of arguments.
static COUNTS: LazyLock<HashMap<String, (&str, &str)>> = LazyLock::new(|| {
    let mut counts = HashMap::new();
    let mut numbers = "";
    for line in TABLE.lines() {
        let Some(names) = line.strip_prefix("  ") else {
            numbers = line.trim_end_matches(':');
            continue;
        };
        for name in names.split(' ') {
            for (prefix, namespace) in PREFIXES {
                if let Some(local) = name.strip_prefix(prefix) {
                    counts.insert(format!("{namespace}{local}"), (name, numbers));
                }
            }
        }
    }
    counts
});

fn accepts(numbers: &str, count: usize) -> bool {
    numbers.split(' ').any(|part| {
        let number = |s: &str| s.parse::<usize>().ok();
        if let Some(least) = part.strip_suffix('+') {
            number(least).is_some_and(|n| count >= n)
        } else if let Some((least, most)) = part.split_once('-') {
            number(least) <= Some(count) && Some(count) <= number(most)
        } else {
            number(part) == Some(count)
        }
    })
}

/// What to log about a call of the function `iri` with `count` arguments, when it is a built-in
/// that does not take that many.
pub(crate) fn wrong(iri: &str, count: usize) -> Option<String> {
    let (name, numbers) = COUNTS.get(iri)?;
    if accepts(numbers, count) {
        return None;
    }
    let s = if count == 1 { "" } else { "s" };
    let takes = match numbers.strip_suffix('+') {
        Some(least) => format!("{least} or more"),
        None => numbers.replace(' ', " or ").replace('-', " to "),
    };
    let aggregate = crate::BOTH
        .iter()
        .find(|(both, _)| count == 1 && name.strip_prefix("st:") == Some(both))
        .map(|(_, aggregate)| {
            format!(
                "; the aggregate of a group is st:{aggregate}, which belongs in SELECT or HAVING"
            )
        })
        .unwrap_or_default();
    Some(format!(
        "function {name} called with {count} argument{s}, and it takes {takes}{aggregate}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxigraph::model::{Literal, NamedNode, Term};

    /// Every built-in function with these prefixes, with what it computes.
    fn functions() -> Vec<(NamedNode, tripletrail_geo::Func)> {
        let mut functions = tripletrail_geo::function_table();
        functions.extend(crate::ttfn::functions());
        functions.extend(crate::temporal::functions(Default::default()));
        functions
    }

    #[test]
    fn the_table_has_every_function() {
        let mut missing: Vec<String> = crate::extension_functions()
            .into_iter()
            .map(NamedNode::into_string)
            .filter(|n| PREFIXES.iter().any(|(_, ns)| n.starts_with(ns)))
            .filter(|n| !COUNTS.contains_key(n))
            .collect();
        missing.sort();
        assert_eq!(
            missing,
            Vec::<String>::new(),
            "add it to argument_counts.txt"
        );
        let known = crate::extension_functions();
        for iri in COUNTS.keys() {
            assert!(
                known.iter().any(|n| n.as_str() == iri),
                "{iri} is no function"
            );
        }
    }

    /// No function gives a value for a number of arguments the table says it does not take, of
    /// arguments many functions take.
    #[test]
    fn a_count_outside_the_table_has_no_value() {
        let wkt = |s: &str| -> Term {
            Literal::new_typed_literal(
                s,
                NamedNode::new_unchecked("http://www.opengis.net/ont/geosparql#wktLiteral"),
            )
            .into()
        };
        let first = [
            wkt("POINT(1 2)"),
            wkt("LINESTRING(0 0,4 0,4 3)"),
            wkt("LINESTRING ZM(0 0 1 1,4 0 2 5,4 3 3 9)"),
            wkt("POLYGON((0 0,4 0,4 4,0 4,0 0))"),
            wkt("MULTIPOINT((0 0),(4 0),(1 3))"),
            Literal::from(1).into(),
            Literal::from("POINT(1 2)").into(),
            Literal::from("2026-12-26").into(),
        ];
        let mut rest = first.to_vec();
        rest.extend([Literal::from(0.5).into(), Literal::from(true).into()]);
        // These ignore what is too much, which is no wrong answer.
        let lenient = [
            "ST_AlphaShape",
            "ST_AsMARC21",
            "ST_AsTWKB",
            "ST_AsX3D",
            "ST_CurveN",
            "ST_CurveToLine",
            "ST_FilterByM",
            "ST_Force3D",
            "ST_Force3DM",
            "ST_Force3DZ",
            "ST_Force4D",
            "ST_ForceCurve",
            "ST_ForceSFS",
            "ST_Hexagon",
            "ST_LargestEmptyCircle",
            "ST_Letters",
            "ST_LineExtend",
            "ST_LineToCurve",
            "ST_LocateAlong",
            "ST_LocateBetween",
            "ST_MaximumInscribedCircle",
            "ST_OptimalAlphaShape",
            "ST_PointM",
            "ST_PointZ",
            "ST_PointZM",
            "ST_QuantizeCoordinates",
            "ST_RemovePoint",
            "ST_RemoveIrrelevantPointsForView",
            "ST_SetEffectiveArea",
            "ST_SimplifyPolygonHull",
            "ST_Square",
        ];
        let mut wrong_counts = std::collections::BTreeSet::new();
        for (name, function) in functions() {
            let Some((short, numbers)) = COUNTS.get(name.as_str()) else {
                continue;
            };
            for count in (0..8).filter(|&n| !accepts(numbers, n)) {
                let most = (1..count).rev().find(|&n| accepts(numbers, n));
                if most.is_some() && lenient.contains(&short.trim_start_matches("st:")) {
                    continue;
                }
                for a in &first {
                    for b in &rest {
                        let mut args = vec![b.clone(); count];
                        if let Some(start) = args.first_mut() {
                            *start = a.clone();
                        }
                        if function(&args).is_some() {
                            wrong_counts.insert(format!("{short} takes {count}"));
                        }
                    }
                }
            }
        }
        assert_eq!(
            wrong_counts.into_iter().collect::<Vec<_>>(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_wrong_count_is_said_with_the_right_one() {
        let of = |name: &str, count| {
            let (prefix, local) = name.split_once(':').unwrap();
            let namespace = PREFIXES
                .iter()
                .find(|(p, _)| p.trim_end_matches(':') == prefix);
            wrong(&format!("{}{local}", namespace.unwrap().1), count)
        };
        assert_eq!(of("st:ST_Union", 2), None);
        assert_eq!(
            of("st:ST_Union", 1).as_deref(),
            Some(
                "function st:ST_Union called with 1 argument, and it takes 2; the aggregate of a \
                 group is st:ST_UnionAgg, which belongs in SELECT or HAVING"
            )
        );
        assert_eq!(
            of("geof:buffer", 4).as_deref(),
            Some("function geof:buffer called with 4 arguments, and it takes 2 to 3")
        );
        assert_eq!(
            of("st:ST_SnapToGrid", 4).as_deref(),
            Some("function st:ST_SnapToGrid called with 4 arguments, and it takes 2 to 3 or 5")
        );
        assert_eq!(
            of("tt:format", 0).as_deref(),
            Some("function tt:format called with 0 arguments, and it takes 1 or more")
        );
        assert_eq!(of("st:ST_Collect", 7), None);
        assert_eq!(wrong("http://example.com/f", 1), None);
    }
}
