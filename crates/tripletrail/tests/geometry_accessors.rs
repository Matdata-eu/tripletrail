//! The functions of one geometry that a query asks of a whole class (`geof:dimension`,
//! `geof:geometryType`, `geof:isEmpty`, `geof:metricLength`, `geof:metricArea`) run on the
//! store's parsed geometries, on ids (#1692), with the evaluator's answers.

use oxigraph::io::RdfFormat;
use oxigraph::model::Term;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const P: &str = "PREFIX ex: <http://example.org/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st: <http://w3id.org/tripletrail/st#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> ";
const EVALUATOR: &str = "#pragma tt.executor spareval\n#pragma tt.id-rewrites off\n";

/// Every kind of geometry, and values that are none, each a few times over.
fn data() -> String {
    let values = [
        r#""POINT(4.35 50.85)"^^geo:wktLiteral"#,
        r#""LINESTRING(4 50, 4.1 50, 4.1 50.2)"^^geo:wktLiteral"#,
        r#""POLYGON((4 50, 4.1 50, 4.1 50.1, 4 50), (4.05 50.01, 4.06 50.01, 4.06 50.02, 4.05 50.01))"^^geo:wktLiteral"#,
        r#""<http://www.opengis.net/def/crs/EPSG/0/31370> LINESTRING(0 0, 30 40)"^^geo:wktLiteral"#,
        r#""<http://www.opengis.net/def/crs/EPSG/0/31370> POLYGON((0 0, 10 0, 10 10, 0 0))"^^geo:wktLiteral"#,
        r#""MULTIPOINT((1 1), (2 2))"^^geo:wktLiteral"#,
        r#""MULTILINESTRING((0 0, 1 1), (2 2, 3 3))"^^geo:wktLiteral"#,
        r#""MULTIPOLYGON(((0 0, 1 0, 1 1, 0 0)), ((5 5, 6 5, 6 6, 5 5)))"^^geo:wktLiteral"#,
        r#""GEOMETRYCOLLECTION(POINT(0 0), LINESTRING(0 0, 1 1))"^^geo:wktLiteral"#,
        r#""POINT EMPTY"^^geo:wktLiteral"#,
        r#""GEOMETRYCOLLECTION EMPTY"^^geo:wktLiteral"#,
        r#""LINESTRING(1 1, 1 1)"^^geo:wktLiteral"#,
        r#""TIN Z(((0 0 0, 1 0 0, 0 1 0, 0 0 0)))"^^geo:wktLiteral"#,
        r#""POLYHEDRALSURFACE Z(((0 0 0, 1 0 0, 1 1 0, 0 0 0)))"^^geo:wktLiteral"#,
        r#""{\"type\":\"LineString\",\"coordinates\":[[4,50],[5,51]]}"^^geo:geoJSONLiteral"#,
        r#""POINT(not a number)"^^geo:wktLiteral"#,
        r#""POINT(1 1)""#,
        r#""text"@en"#,
        "7",
        "1.5",
        "ex:iri",
        "_:blank",
    ];
    let mut ttl = String::from(
        "@prefix ex: <http://example.org/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..values.len() * 4 {
        ttl.push_str(&format!("ex:s{i} a ex:Thing ; ex:n {i} .\n"));
        // Some have no geometry.
        if i % 11 != 5 {
            ttl.push_str(&format!(
                "ex:s{i} geo:asWKT {} .\n",
                values[i % values.len()]
            ));
        }
    }
    ttl
}

/// The rows, with doubles to 12 digits: a `SUM` on ids is rounded once (#62).
fn rows(e: &Engine, query: &str) -> Vec<String> {
    let QueryResults::Solutions(solutions) =
        e.query(query).unwrap_or_else(|x| panic!("{x}\n{query}"))
    else {
        panic!("not a SELECT")
    };
    let mut out: Vec<String> = solutions
        .map(|s| {
            let mut cells: Vec<String> = s
                .unwrap()
                .iter()
                .map(|(v, t)| match t {
                    Term::Literal(l) if l.datatype().as_str().ends_with("#double") => {
                        format!("{v}={:.11e}", l.value().parse::<f64>().unwrap())
                    }
                    t => format!("{v}={t}"),
                })
                .collect();
            cells.sort();
            cells.join(" ")
        })
        .collect();
    out.sort();
    out
}

#[test]
fn a_geometrys_functions_match_the_evaluator() {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    let all = "?s a ex:Thing ; geo:asWKT ?g .";
    let optional = "?s a ex:Thing . OPTIONAL { ?s geo:asWKT ?g }";
    let mut queries = Vec::new();
    for from in [all, optional] {
        for f in [
            "geof:dimension",
            "geof:geometryType",
            "geof:isEmpty",
            "geof:metricLength",
            "geof:metricArea",
        ] {
            queries.push(format!("SELECT ?s ?v {{ {from} BIND({f}(?g) AS ?v) }}"));
            queries.push(format!("SELECT ?s (STR({f}(?g)) AS ?v) {{ {from} }}"));
            queries.push(format!(
                "SELECT ?v (COUNT(*) AS ?n) {{ {from} BIND({f}(?g) AS ?v) }} GROUP BY ?v"
            ));
            queries.push(format!(
                "SELECT ?s {{ {from} FILTER(BOUND(?g) && {f}(?g)) }}"
            ));
            queries.push(format!("SELECT ?s {{ {from} FILTER(!{f}(?g)) }}"));
            queries.push(format!(
                "SELECT (COUNT(*) AS ?n) {{ {from} FILTER({f}(?g) = {f}(?g)) }}"
            ));
        }
        for filter in [
            "geof:dimension(?g) = 1",
            "geof:dimension(?g) != 1",
            "geof:dimension(?g) IN (0, 2)",
            "geof:dimension(?g) + 1 > ?n / 10",
            "geof:metricLength(?g) > 1000",
            "geof:metricArea(?g) >= 50 && geof:metricArea(?g) < 1e9",
            "geof:isEmpty(?g)",
            "!geof:isEmpty(?g) || geof:dimension(?g) = -1",
            "geof:isEmpty(?g) = false",
            "geof:geometryType(?g) = \"http://www.opengis.net/ont/sf#Point\"^^xsd:anyURI",
            "STRENDS(STR(geof:geometryType(?g)), \"String\")",
            "IF(geof:dimension(?g) = 1, geof:metricLength(?g), 5) > 10",
        ] {
            queries.push(format!(
                "SELECT ?s {{ {from} ?s ex:n ?n FILTER({filter}) }}"
            ));
            queries.push(format!(
                "SELECT (COUNT(?s) AS ?c) {{ {from} ?s ex:n ?n FILTER({filter}) }}"
            ));
        }
        queries.push(format!(
            "SELECT ?v (COUNT(DISTINCT ?s) AS ?n) {{ {from}
               BIND(STRAFTER(STR(geof:geometryType(?g)), \"#\") AS ?v) }} GROUP BY ?v"
        ));
        for (d, f) in [(1, "metricLength"), (2, "metricArea")] {
            let lines = format!("{from} FILTER(geof:dimension(?g) = {d}) BIND(geof:{f}(?g) AS ?v)");
            queries.push(format!(
                "SELECT ?s ?v {{ {lines} FILTER(?v >= 50) }} ORDER BY ?v LIMIT 5"
            ));
            queries.push(format!(
                "SELECT (MIN(?v) AS ?a) (MAX(?v) AS ?b) (AVG(?v) AS ?c) {{ {lines} }}"
            ));
            queries.push(format!("SELECT (SUM(geof:{f}(?g)) AS ?a) {{ {lines} }}"));
            // As the Search page's bars ask.
            for bars in [
                format!("{lines} FILTER(isNumeric(?v))"),
                format!("{lines} FILTER(BOUND(?v)) FILTER(isNumeric(?v))"),
                format!("{lines} FILTER(!isNumeric(?v / 0) || isNumeric(?v))"),
            ] {
                queries.push(format!(
                    "SELECT (MIN(?v) AS ?a) (MAX(?v) AS ?b) (COUNT(DISTINCT ?s) AS ?c)
                 (MIN(?w) AS ?d) {{ {bars} BIND(IF(?v = FLOOR(?v), 1, 0) AS ?w) }}"
                ));
                queries.push(format!(
                    "SELECT ?b (COUNT(DISTINCT ?s) AS ?c) {{ {bars}
                 BIND(IF(?v >= 1e5, 9, FLOOR((?v - 10.5) / 1e4)) AS ?b) }} GROUP BY ?b"
                ));
                queries.push(format!(
                    "SELECT ?s {{ {bars} FILTER(?v * 2 > 100 && ?v != 50) }}"
                ));
            }
        }
    }
    // Values that are not in the store, and are no numbers.
    queries.push(format!(
        "SELECT ?s ?v {{ {all} BIND(CONCAT(STR(?s), \"x\") AS ?v) FILTER(!isNumeric(?v)) }}"
    ));
    queries.push(format!(
        "SELECT (MIN(?v) AS ?a) (MAX(?v) AS ?b) {{ {all} ?s ex:n ?n BIND(?n / 7 AS ?v) }}"
    ));
    // A geometry that only this query knows.
    queries.push(format!(
        "SELECT ?s ?v {{ {all} BIND(geof:envelope(?g) AS ?e) BIND(geof:dimension(?e) AS ?v) }}"
    ));
    let mut slow = Vec::new();
    for q in &queries {
        let (ids, evaluator) = (
            rows(&e, &format!("{P}{q}")),
            rows(&e, &format!("{EVALUATOR}{P}{q}")),
        );
        assert_eq!(ids, evaluator, "{q}");
        let plan = e.explain(&format!("{P}{q}")).unwrap();
        // What a `BIND` gives, as on the Search page, is not computed row by row. A division by
        // zero, an OPTIONAL and a geometry the query makes may be the evaluator's.
        let on_ids = q.contains("BIND(")
            && !["?v / 0", "?v != 50", "OPTIONAL", "geof:envelope"]
                .iter()
                .any(|part| q.contains(part));
        if on_ids && !plan.contains(r#""executor":"ids""#) {
            slow.push(q);
        }
    }
    assert!(slow.is_empty(), "{slow:#?}");
}
