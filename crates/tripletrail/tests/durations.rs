//! Durations added up, averaged, multiplied and divided (#2221), in the id executor and in the
//! evaluator, on both stores.

use oxigraph::io::RdfFormat;
use oxigraph::model::Term;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const EVALUATOR: &str = "#pragma tt.executor spareval\n#pragma tt.id-rewrites off\n";
const DATA: &str = r#"
@prefix ex: <http://example.org/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:a ex:at ex:b1 ; ex:day "PT10H"^^xsd:dayTimeDuration ; ex:month "P1Y"^^xsd:yearMonthDuration ;
  ex:any "PT1H"^^xsd:duration ; ex:mixed "PT1H"^^xsd:dayTimeDuration ;
  ex:from "2026-01-01T00:00:00Z"^^xsd:dateTime ; ex:to "2026-01-01T06:00:00Z"^^xsd:dateTime .
ex:b ex:at ex:b1 ; ex:day "P1DT2H"^^xsd:dayTimeDuration ; ex:month "P1M"^^xsd:yearMonthDuration ;
  ex:any "PT30M"^^xsd:duration ; ex:mixed 3 ;
  ex:from "2026-01-02T00:00:00Z"^^xsd:dateTime ; ex:to "2026-01-02T09:00:00Z"^^xsd:dateTime .
ex:c ex:at ex:b2 ; ex:day "PT1M30S"^^xsd:dayTimeDuration ; ex:month "-P3M"^^xsd:yearMonthDuration ;
  ex:any "P1D"^^xsd:duration ; ex:mixed "PT1H"^^xsd:dayTimeDuration ;
  ex:from "2026-01-03T00:00:00Z"^^xsd:dateTime ; ex:to "2026-01-03T00:20:00Z"^^xsd:dateTime .
"#;

fn engines() -> Vec<Engine> {
    let engines = vec![
        Engine::new_tripletrail(),
        Engine::from_store(oxigraph::store::Store::new().unwrap()),
    ];
    for e in &engines {
        e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    }
    engines
}

/// The answer as `value^^type` cells, rows sorted.
fn answer(engine: &Engine, query: &str) -> Vec<String> {
    let QueryResults::Solutions(solutions) = engine.query(query).unwrap() else {
        panic!("not a SELECT")
    };
    let names = solutions.variables().to_vec();
    let mut rows: Vec<String> = solutions
        .map(|s| {
            let s = s.unwrap();
            let cell = |v| match s.get(v) {
                None => "-".to_owned(),
                Some(Term::Literal(l)) => {
                    let datatype = l.datatype().as_str().rsplit('#').next().unwrap();
                    // Oxigraph's store writes a whole decimal without a fraction.
                    let value = match datatype {
                        "decimal" => l.value().trim_end_matches(".0"),
                        _ => l.value(),
                    };
                    format!("{value} {datatype}")
                }
                Some(t) => t.to_string().rsplit('/').next().unwrap().replace('>', ""),
            };
            names.iter().map(cell).collect::<Vec<_>>().join(", ")
        })
        .collect();
    rows.sort();
    rows
}

fn check(query: &str, expected: &[&str]) {
    let prefixes =
        "PREFIX ex: <http://example.org/> PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> ";
    for engine in engines() {
        for pragma in ["", "#pragma tt.executor ids\n", EVALUATOR] {
            let got = answer(&engine, &format!("{pragma}{prefixes}{query}"));
            assert_eq!(got, expected, "{pragma}{query}");
        }
    }
}

#[test]
fn durations_add_up() {
    check(
        "SELECT (SUM(?d) AS ?s) (AVG(?d) AS ?a) (MAX(?d) AS ?m) { ?x ex:day ?d }",
        &["P1DT12H1M30S dayTimeDuration, PT12H30S dayTimeDuration, P1DT2H dayTimeDuration"],
    );
    check(
        "SELECT ?b (SUM(?d) AS ?s) (AVG(?d) AS ?a) { ?x ex:at ?b ; ex:day ?d } GROUP BY ?b",
        &[
            "b1, P1DT12H dayTimeDuration, PT18H dayTimeDuration",
            "b2, PT1M30S dayTimeDuration, PT1M30S dayTimeDuration",
        ],
    );
    check(
        "SELECT ?b (SUM(?to - ?from) AS ?s) { ?x ex:at ?b ; ex:from ?from ; ex:to ?to } GROUP BY ?b",
        &["b1, PT15H dayTimeDuration", "b2, PT20M dayTimeDuration"],
    );
    // Months: the sum passes below nothing, and an average is a whole number of months.
    check(
        "SELECT (SUM(?d) AS ?s) (AVG(?d) AS ?a) { ?x ex:month ?d }",
        &["P10M yearMonthDuration, P3M yearMonthDuration"],
    );
    check(
        "SELECT (SUM(?d) AS ?s) (AVG(?d) AS ?a) { ?x ex:any ?d }",
        &["P1DT1H30M duration, PT8H30M duration"],
    );
    // Months and hours: a sum has both, an average has no value.
    check(
        "SELECT (SUM(?d) AS ?s) (AVG(?d) AS ?a) { VALUES ?d { \"P1M\"^^xsd:yearMonthDuration \"PT1H\"^^xsd:dayTimeDuration } }",
        &["P1MT1H duration, -"],
    );
    check(
        "SELECT (SUM(DISTINCT ?d) AS ?s) { VALUES ?d { \"PT1H\"^^xsd:dayTimeDuration \"PT1H\"^^xsd:dayTimeDuration } }",
        &["PT1H dayTimeDuration"],
    );
}

#[test]
fn durations_and_numbers_do_not_add_up() {
    check(
        "SELECT (SUM(?d) AS ?s) (AVG(?d) AS ?a) { ?x ex:mixed ?d }",
        &["-, -"],
    );
    for order in [
        "0 \"PT1H\"^^xsd:dayTimeDuration",
        "\"PT1H\"^^xsd:dayTimeDuration 0",
    ] {
        check(
            &format!("SELECT (SUM(?d) AS ?s) {{ VALUES ?d {{ {order} }} }}"),
            &["-"],
        );
    }
    check(
        "SELECT (SUM(?d) AS ?s) (AVG(?d) AS ?a) { ?x ex:none ?d }",
        &["0 integer, 0 integer"],
    );
}

#[test]
fn durations_times_and_divided_by() {
    let d = "\"P1DT2H\"^^xsd:dayTimeDuration";
    let m = "\"P2Y11M\"^^xsd:yearMonthDuration";
    for (e, expected) in [
        (format!("{d} * 2"), "P2DT4H dayTimeDuration"),
        (format!("1.5 * {d}"), "P1DT15H dayTimeDuration"),
        (format!("{d} / 2"), "PT13H dayTimeDuration"),
        (format!("{d} * 0.1e0"), "PT2H36M dayTimeDuration"),
        (format!("{d} / \"PT1H\"^^xsd:dayTimeDuration"), "26 decimal"),
        (format!("{d} / \"PT1H\"^^xsd:duration"), "26 decimal"),
        (format!("{d} / 0"), "-"),
        (format!("{d} / 0e0"), "-"),
        (format!("{d} * \"NaN\"^^xsd:double"), "-"),
        (format!("{d} * \"INF\"^^xsd:double"), "-"),
        (format!("{d} / \"INF\"^^xsd:double"), "PT0S dayTimeDuration"),
        (format!("{d} / \"PT0S\"^^xsd:dayTimeDuration"), "-"),
        (format!("{d} * {d}"), "-"),
        (format!("2 / {d}"), "-"),
        (format!("{d} * \"2\""), "-"),
        // The examples of XPath and XQuery Functions 3.1.
        (format!("{m} * 2.3"), "P6Y9M yearMonthDuration"),
        (format!("{m} / 1.5"), "P1Y11M yearMonthDuration"),
        (
            "\"P3Y4M\"^^xsd:yearMonthDuration / \"-P1Y4M\"^^xsd:yearMonthDuration".into(),
            "-2.5 decimal",
        ),
        (
            "\"PT2H10M\"^^xsd:dayTimeDuration * 2.1".into(),
            "PT4H33M dayTimeDuration",
        ),
        (
            "\"P1DT2H30M10.5S\"^^xsd:dayTimeDuration / 1.5".into(),
            "PT17H40M7S dayTimeDuration",
        ),
        (format!("{m} / {d}"), "-"),
        // Months and days together are not one amount.
        ("\"P1M1D\"^^xsd:duration * 2".into(), "-"),
        ("\"P1M\"^^xsd:duration * 2".into(), "P2M duration"),
    ] {
        check(&format!("SELECT ({e} AS ?r) {{ }}"), &[expected]);
    }
    check(
        "SELECT ?x (?d * 2 AS ?r) (?d / \"PT1H\"^^xsd:dayTimeDuration AS ?h) { ?x ex:day ?d FILTER(?d * 2 > \"PT1H\"^^xsd:dayTimeDuration) }",
        &[
            "a, PT20H dayTimeDuration, 10 decimal",
            "b, P2DT4H dayTimeDuration, 26 decimal",
        ],
    );
}
