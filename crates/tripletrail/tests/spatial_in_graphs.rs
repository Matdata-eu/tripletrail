//! Spatial joins inside `GRAPH`: planned as the same join without it, with the same answers as
//! testing every pair.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
"#;

/// Roads and zones in the graphs `ex:g1` and `ex:g2` and in the default graph. Each graph has
/// the features of the same names, in part at another place, so a join over two graphs has rows
/// that no graph has by itself.
fn engine() -> Engine {
    let mut trig = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for (graph, shift) in [("ex:g1", 0), ("ex:g2", 3), ("", 5)] {
        trig += &format!("{graph} {{\n");
        for n in 0..40 {
            // Every fourth feature is at the same place in every graph.
            let at = if n % 4 == 0 { n } else { n + shift };
            let (x, y) = (
                4.0 + f64::from(at % 8) * 0.01,
                50.0 + f64::from(at / 8) * 0.01,
            );
            trig += &format!(
                "ex:r{n} a ex:Road ; ex:nr {n} ; geo:hasGeometry [ geo:asWKT \"LINESTRING({x} {y}, {} {y})\"^^geo:wktLiteral ] .\n",
                x + 0.012
            );
            if n % 3 != 0 {
                let (a, b) = (x + 0.004, y + 0.004);
                trig += &format!(
                    "ex:z{n} a ex:Zone ; ex:nr {} ; geo:hasGeometry [ geo:asWKT \"POLYGON(({x} {}, {a} {}, {a} {b}, {x} {b}, {x} {}))\"^^geo:wktLiteral ] .\n",
                    n % 5,
                    y - 0.001,
                    y - 0.001,
                    y - 0.001
                );
            }
        }
        trig += "}\n";
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    e
}

fn sorted(e: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!()
    };
    let mut out: Vec<String> = s
        .map(|r| {
            let mut row: Vec<_> = r.unwrap().iter().map(|(v, t)| format!("{v}={t}")).collect();
            row.sort();
            row.join(" ")
        })
        .collect();
    out.sort();
    out
}

/// The rows, the same with and without the spatial rewrite.
fn check(e: &Engine, q: &str) -> Vec<String> {
    e.set_spatial_rewrite(false);
    let scan = sorted(e, q);
    e.set_spatial_rewrite(true);
    let joined = sorted(e, q);
    assert_eq!(scan, joined, "different results for {q}");
    joined
}

const ROADS: &str = "?r a ex:Road ; ex:nr ?n ; geo:hasGeometry/geo:asWKT ?a .";
const ZONES: &str = "?z a ex:Zone ; ex:nr ?m ; geo:hasGeometry/geo:asWKT ?b .";
const TESTS: [&str; 3] = [
    "geof:sfIntersects(?a, ?b)",
    "geof:distance(?a, ?b, uom:metre) < 200",
    "geof:sfIntersects(?b, geof:buffer(?a, 100, uom:metre))",
];

#[test]
fn a_join_in_a_named_graph_is_the_join_without_graph() {
    let e = engine();
    for test in TESTS {
        let whole = check(
            &e,
            &format!("SELECT ?r ?z {{ {ROADS} {ZONES} FILTER({test}) }}"),
        );
        assert!(!whole.is_empty());
        for q in [
            format!("GRAPH ex:g1 {{ {ROADS} {ZONES} FILTER({test}) }}"),
            format!("GRAPH ex:g1 {{ {ROADS} {ZONES} }} FILTER({test})"),
            format!("GRAPH ex:g1 {{ {{ SELECT ?r ?z {{ {ROADS} {ZONES} FILTER({test}) }} }} }}"),
            format!("GRAPH ex:g1 {{ {ROADS} {ZONES} FILTER({test} && ?n > ?m) FILTER(?m > 1) }}"),
        ] {
            let rows = check(&e, &format!("SELECT ?r ?z {{ {q} }}"));
            assert!(!rows.is_empty(), "{q}");
            let stats = e.last_spatial_stats();
            assert_eq!(stats.joins, 1, "{q}");
            // On term ids: each side is read by itself, in its graph.
            let decisions = format!("{:?}", stats.decisions);
            assert!(decisions.contains("IdJoin"), "{q}: {decisions}");
        }
    }
}

#[test]
fn the_same_feature_in_two_graphs_joins_within_each() {
    let e = engine();
    for test in TESTS {
        let rows = check(
            &e,
            &format!("SELECT ?g ?r ?z {{ GRAPH ?g {{ {ROADS} {ZONES} FILTER({test}) }} }}"),
        );
        let mut by_graph = Vec::new();
        for g in ["ex:g1", "ex:g2"] {
            by_graph.extend(check(
                &e,
                &format!(
                    "SELECT ?g ?r ?z {{ GRAPH {g} {{ {ROADS} {ZONES} FILTER({test}) }} BIND({g} AS ?g) }}"
                ),
            ));
        }
        by_graph.sort();
        assert_eq!(rows, by_graph, "{test}");
    }
}

/// Two large classes in `GRAPH ?g`: only their geometries are paired, not every one of the
/// dataset.
#[test]
fn large_classes_in_any_graph_pair_their_own_geometries() {
    let e = engine();
    let mut others = String::from("PREFIX ex: <http://example.com/> INSERT DATA {");
    for (n, graph) in (0..60).flat_map(|n| [(n, "ex:g1"), (n, "ex:g3")]) {
        others += &format!(
            " GRAPH {graph} {{ ex:o{n} a ex:Other ; <http://www.opengis.net/ont/geosparql#asWKT> \"POINT({} 50.0)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> }}",
            4.0 + f64::from(n) * 0.001
        );
    }
    e.update(&(others + " }")).unwrap();
    let (roads, zones) = (
        "?r a ex:Road ; geo:hasGeometry/geo:asWKT ?a .",
        "?z a ex:Zone ; geo:hasGeometry/geo:asWKT ?b .",
    );
    for test in TESTS {
        for (q, planned) in [
            (
                format!("GRAPH ?g {{ {roads} {zones} FILTER({test}) }}"),
                true,
            ),
            (
                format!("GRAPH ?g {{ {roads} {zones} }} FILTER({test})"),
                true,
            ),
            (
                format!("GRAPH ?g {{ {roads} {zones} FILTER({test}) }} ?r ex:nr 8"),
                false,
            ),
            (
                format!(
                    "VALUES ?g {{ ex:g2 ex:g3 }} GRAPH ?g {{ {roads} {zones} FILTER({test}) }}"
                ),
                true,
            ),
            (
                format!("GRAPH ?g {{ {roads} }} GRAPH ?g {{ {zones} }} FILTER({test})"),
                false,
            ),
            // The graph is a value of its own triples too.
            (
                format!("GRAPH ?g {{ {roads} {zones} ?g a ?r FILTER({test}) }}"),
                false,
            ),
        ] {
            let rows = check(&e, &format!("SELECT * {{ {q} }}"));
            let stats = e.last_spatial_stats();
            // The test of a buffer computed from one side is planned in another way.
            if planned && !test.contains("buffer") {
                assert!(!rows.is_empty(), "{q}");
                assert_eq!((stats.joins, stats.sides_evaluated), (1, 2), "{q}");
                // The roads that meet a zone in some graph; no pair of two roads or others.
                assert!(stats.candidates < 100, "{q}: {}", stats.candidates);
            }
        }
    }
}

#[test]
fn other_parts_beside_the_join() {
    let e = engine();
    let near = "geof:distance(?a, ?b, uom:metre)";
    let meets = "geof:sfIntersects(?a, ?b)";
    let queries = [
        format!("{ROADS} {ZONES} BIND({near} AS ?d) FILTER(?d < 200)"),
        format!("BIND(200 AS ?far) {ROADS} {ZONES} FILTER({near} < ?far)"),
        format!("VALUES ?far {{ 100 200 }} {ROADS} {ZONES} FILTER({near} < ?far)"),
        format!("VALUES ?n {{ 1 5 8 13 }} {ROADS} {ZONES} FILTER({meets})"),
        format!("{ROADS} OPTIONAL {{ {ZONES} FILTER({meets}) }}"),
        format!("{ROADS} {ZONES} FILTER({meets}) OPTIONAL {{ ?z ex:none ?o }}"),
        format!("{ROADS} {ZONES} FILTER({meets}) MINUS {{ ?z ex:nr 2 }}"),
        format!("{ROADS} {ZONES} FILTER({meets}) FILTER NOT EXISTS {{ ?z ex:nr 2 }}"),
        format!("{ROADS} FILTER NOT EXISTS {{ {ZONES} FILTER({meets}) }}"),
        format!(
            "{{ {ROADS} {ZONES} FILTER({meets}) }} UNION {{ {ROADS} {ZONES} FILTER({near} < 50) }}"
        ),
        format!(
            "{{ SELECT ?r (COUNT(?z) AS ?c) {{ {ROADS} {ZONES} FILTER({meets}) }} GROUP BY ?r }}"
        ),
        format!("{{ SELECT (COUNT(*) AS ?c) {{ {ROADS} {ZONES} FILTER({meets}) }} }}"),
        format!("{{ {ROADS} {ZONES} FILTER({meets}) }} UNION {{ BIND(1 AS ?one) }}"),
        format!("{{ {ROADS} {ZONES} FILTER({meets}) }} UNION {{ VALUES ?one {{ 1 2 }} }}"),
        format!("{{ {ROADS} {ZONES} FILTER({meets}) }} UNION {{ }}"),
        format!("OPTIONAL {{ {ROADS} {ZONES} FILTER({meets}) }}"),
        format!("{ROADS} {ZONES} FILTER({meets} && ?g = ex:g1)"),
        format!("{ROADS} {ZONES} ?r (ex:none|a) ?type FILTER({meets})"),
        format!("GRAPH ex:g2 {{ {ROADS} }} {ZONES} FILTER({meets})"),
    ];
    let mut found = 0;
    for inner in &queries {
        // `ex:missing` has no triples.
        for graph in ["ex:g1", "?g", "ex:missing"] {
            found += check(&e, &format!("SELECT * {{ GRAPH {graph} {{ {inner} }} }}")).len();
        }
        // The graph's rows meet a triple outside it.
        check(
            &e,
            &format!("SELECT * {{ ?s ex:nr 7 . GRAPH ex:missing {{ {inner} }} }}"),
        );
        check(
            &e,
            &format!("SELECT * FROM NAMED ex:g2 {{ GRAPH ex:g2 {{ {inner} }} }}"),
        );
        check(
            &e,
            &format!(
                "SELECT * {{ {{ GRAPH ex:g1 {{ {inner} }} }} UNION {{ GRAPH ex:g2 {{ {inner} }} }} }}"
            ),
        );
    }
    assert!(found > 1000, "{found}");
}

/// A relation triple exists in the rewrite only, so the FILTER is what it is compared with.
#[test]
fn a_relation_triple_beside_a_test() {
    let e = engine();
    let near = "geof:distance(?a, ?b, uom:metre) < 200";
    for graph in ["ex:g1", "?g", "ex:missing"] {
        let of = |relation: &str| {
            sorted(
                &e,
                &format!(
                    "SELECT * {{ GRAPH {graph} {{ {ROADS} {ZONES} {relation} FILTER({near}) }} }}"
                ),
            )
        };
        let rows = of("?z geo:sfIntersects ?r .");
        assert_eq!(rows.is_empty(), graph == "ex:missing");
        assert_eq!(rows, of("FILTER(geof:sfIntersects(?b, ?a))"), "{graph}");
    }
}

#[test]
fn an_update_joins_in_its_graph() {
    let update = format!(
        "{PREFIXES} INSERT {{ GRAPH ex:out {{ ?r ex:crosses ?z }} }} WHERE {{ GRAPH ex:g1 {{ {ROADS} {ZONES} FILTER({}) }} }}",
        TESTS[0]
    );
    let crossed = |rewrite: bool| {
        let e = engine();
        e.set_spatial_rewrite(rewrite);
        e.update(&update).unwrap();
        sorted(&e, "SELECT ?r ?z { GRAPH ex:out { ?r ex:crosses ?z } }")
    };
    let rows = crossed(true);
    assert!(!rows.is_empty());
    assert_eq!(rows, crossed(false));
}
