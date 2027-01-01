//! `REGEX`, `REPLACE` and `sh:pattern` within the limits of a query: patterns that take long stop
//! with the query, one that is kept counts against its memory, and shapes have a limit together.

use oxigraph::io::RdfFormat;
use oxigraph::model::{GraphNameRef, NamedNode};
use oxigraph::sparql::{CancellationToken, QueryResults};
use std::time::{Duration, Instant};
use tripletrail::Engine;

fn engine() -> Engine {
    let d: String = (0..2_000)
        .map(|i| format!("<urn:s{i}> <urn:v> {i} ; <urn:l> \"name{i}\" .\n"))
        .collect();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, d.as_bytes()).unwrap();
    engine
}

fn error_or_count(engine: &Engine, query: &str) -> Result<usize, String> {
    match engine.query(query).map_err(|e| e.to_string())? {
        QueryResults::Solutions(mut s) => {
            s.try_fold(0, |n, r| r.map(|_| n + 1).map_err(|e| e.to_string()))
        }
        _ => unreachable!(),
    }
}

#[test]
fn patterns_that_take_long_stop_with_the_query() {
    let engine = engine();
    // Each takes long: the rows of one look at the token are far too many.
    let wide = "[ -\u{10FFFF}]".repeat(20);
    let pattern = format!("CONCAT(\"{wide}\", STR(?v))");
    let fixed: Vec<String> = (0..29)
        .map(|i| format!("REGEX(?l, \"{wide}{i}\", \"i\")"))
        .collect();
    let one = "([a-m]?[a-z]?){3000}[0-9A-Z]";
    let doubled: String = (1..13)
        .map(|i| format!("BIND(CONCAT(?t{0}, ?t{0}) AS ?t{i}) ", i - 1))
        .collect();
    let text = format!(
        "BIND(CONCAT(\"{}\", STR(?v)) AS ?t0) {doubled}",
        "a".repeat(200)
    );
    for expression in [
        format!("FILTER(REGEX(?l, {pattern}, \"i\"))"),
        format!("BIND(REPLACE(?l, {pattern}, \"x\", \"i\") AS ?r)"),
        format!("BIND(IF(REGEX(?l, {pattern}, \"i\"), 1, 2) AS ?r)"),
        format!("FILTER({})", fixed.join(" || ")),
        // One match that would take minutes.
        format!("{text} FILTER(REGEX(?t12, \"{one}\"))"),
        format!("{text} BIND(REPLACE(?t12, \"{one}\", \"x\") AS ?r)"),
        // One that is short, for each of many matches of a text.
        format!("{text} BIND(REPLACE(?t12, \"a.*z|a\", \"\") AS ?r)"),
    ] {
        let token = CancellationToken::new();
        let limited = engine.with_cancellation_token(token.clone());
        let started = Instant::now();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            token.cancel();
        });
        let query = format!("SELECT * {{ ?s <urn:v> ?v ; <urn:l> ?l {expression} }}");
        assert!(error_or_count(&limited, &query).is_err(), "{expression}");
        canceller.join().unwrap();
        // One pattern takes a second or two without optimisation; the rows would take an hour.
        let took = started.elapsed();
        assert!(took < Duration::from_secs(60), "{took:?}");
    }
}

#[test]
fn patterns_of_the_rows_are_theirs() {
    let engine = engine();
    let query = "SELECT ?l { VALUES (?p ?f) { (\"^NAME1$\" \"i\") (\"^NAME1$\" \"\") (\"e2$\" \"\") \
                 (\"(\" \"\") (\"e3$\" \"\") (\"e3$\" \"\") } ?s <urn:l> ?l FILTER(REGEX(?l, ?p, ?f)) }";
    assert_eq!(error_or_count(&engine, query), Ok(4));
}

#[test]
fn a_kept_pattern_counts_against_the_memory() {
    let engine = engine();
    let query = |n: usize, text: &str| {
        let tests: Vec<String> = (0..n)
            .map(|i| format!("REGEX({text}, \"^\\\\p{{L}}{{8}}{i}$\")"))
            .collect();
        format!(
            "SELECT ?s {{ ?s <urn:l> ?l FILTER({}) }}",
            tests.join(" || ")
        )
    };
    let limited =
        engine.with_cancellation_token(CancellationToken::new().with_memory_limit(8 << 20));
    // `RAND` leaves it to the evaluator; many patterns are left to it too.
    let random = "CONCAT(?l, STR(RAND()))";
    for (few, many, text) in [(2, 30, random), (2, 60, "?l")] {
        assert_eq!(error_or_count(&limited, &query(few, text)), Ok(0));
        let refused = error_or_count(&limited, &query(many, text)).unwrap_err();
        assert!(refused.contains("memory"), "{refused}");
    }
    // Small ones are answered, however many.
    let small: Vec<String> = (0..60).map(|i| format!("REGEX(?l, \"e{i}$\")")).collect();
    let query = format!(
        "SELECT ?s {{ ?s <urn:l> ?l FILTER({}) }}",
        small.join(" || ")
    );
    assert_eq!(error_or_count(&engine, &query), Ok(60));
}

/// A pattern past a limit is an error with the pattern in it, not an empty answer (#2608).
#[test]
fn a_large_pattern_is_answered_or_refused() {
    for engine in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()] {
        let data = "<urn:a> <urn:l> \"abc\" . <urn:b> <urn:l> \"a c\" .";
        engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
        let count = |tests: &str| {
            let query = format!("SELECT ?s {{ ?s <urn:l> ?l {tests} }}");
            error_or_count(&engine, &query)
        };
        // One for the query, one for each row, and one that the evaluator computes itself.
        let kinds = |pattern: &str| {
            [
                format!("\"{pattern}\""),
                format!("CONCAT(\"{pattern}\", SUBSTR(STR(?s), 1, 0))"),
                format!("CONCAT(\"{pattern}\", SUBSTR(STR(RAND()), 1, 0))"),
            ]
        };
        for pattern in [r"^\\w{1,20}$", r"^\\w{1,100}$"] {
            for p in kinds(pattern) {
                for tests in [
                    format!("FILTER(REGEX(?l, {p}))"),
                    format!("FILTER(!REGEX(?l, {p}))"),
                    format!("FILTER(REPLACE(?l, {p}, \"x\") = \"x\")"),
                    format!("BIND(REPLACE(?l, {p}, \"x\") AS ?r) FILTER(?r = \"x\")"),
                ] {
                    assert_eq!(count(&tests), Ok(1), "{tests}");
                }
            }
        }
        let long = "a".repeat(300_000);
        for pattern in [r"^\\w{1,900}$", &long] {
            for p in kinds(pattern) {
                for tests in [
                    format!("FILTER(REGEX(?l, {p}))"),
                    format!("FILTER(!REGEX(?l, {p}))"),
                    format!("FILTER(COALESCE(REGEX(?l, {p}), true))"),
                    format!("BIND(REPLACE(?l, {p}, \"x\") AS ?r)"),
                    format!("OPTIONAL {{ ?s <urn:l> ?m FILTER(REGEX(?m, {p})) }}"),
                ] {
                    let start: String = tests.chars().take(80).collect();
                    let error = count(&tests).expect_err(&start);
                    assert!(error.contains("too large"), "{start}: {error}");
                    assert!(error.len() < 400, "{start}: {}", error.len());
                }
            }
        }
        // On a long text too, which is read in steps.
        let doubled: String = (1..14)
            .map(|i| format!("BIND(CONCAT(?t{0}, ?t{0}) AS ?t{i}) ", i - 1))
            .collect();
        for (test, answer) in [
            (r#"REGEX(?t13, "^\\w{1,100}$")"#, 0),
            (r#"REGEX(?t13, "\\w \\w{1,100}$")"#, 1),
            (r#"STRLEN(REPLACE(?t13, "\\w+", "")) = 8192"#, 1),
            (r#"STRLEN(REPLACE(?t13, "(\\w)(\\w*)", "$1")) = 16385"#, 1),
        ] {
            let long = format!("BIND(CONCAT(?l, \"d\") AS ?t0) {doubled} FILTER({test})");
            assert_eq!(count(&long), Ok(answer), "{test}");
        }
        // Groups are read near each match, so that a plain pattern is not refused.
        let longer = r#"BIND(CONCAT("ab cde", ?l) AS ?t0)"#;
        let longer = (1..18).fold(longer.to_owned(), |all, i| {
            format!("{all} BIND(CONCAT(?t{0}, ?t{0}) AS ?t{i})", i - 1)
        });
        let test = r#"STRLEN(REPLACE(?t17, "(\\w)\\w*", "$1$1")) > 100000"#;
        assert_eq!(count(&format!("{longer} FILTER({test})")), Ok(2));
        // One with a fault has no value, as before.
        assert_eq!(count("FILTER(REGEX(?l, \"(\"))"), Ok(0));
        assert_eq!(count("FILTER(COALESCE(REGEX(?l, \"(\"), true))"), Ok(2));
    }
}

#[test]
fn the_patterns_of_shapes_have_a_limit() {
    let shapes = |n: usize, pattern: &str, flags: &str| {
        let mut out = String::from("@prefix sh: <http://www.w3.org/ns/shacl#> .\n");
        for i in 0..n {
            out += &format!(
                "<urn:shape{i}> a sh:NodeShape ; sh:targetSubjectsOf <urn:l> ; sh:property [ \
                 sh:path <urn:l> ; sh:pattern \"{pattern}{i}\" ; sh:flags \"{flags}\" ] .\n"
            );
        }
        out
    };
    let refused = |shapes: String| {
        let graph = NamedNode::new_unchecked("urn:shapes");
        let engine = Engine::new_tripletrail();
        engine
            .load_into(graph.clone(), RdfFormat::Turtle, shapes.as_bytes())
            .unwrap();
        engine
            .validate_results(&graph, GraphNameRef::DefaultGraph, &mut |_| {})
            .unwrap_err()
            .to_string()
    };
    let one = refused(shapes(1, &"\\\\c".repeat(200_000), ""));
    assert!(one.contains("too long") && one.len() < 1_000, "{one}");
    let wide = refused(shapes(1, &"[ -\u{10FFFF}]".repeat(10_000), "i"));
    assert!(wide.contains("large classes"), "{wide}");
    for many in [
        shapes(400, "\\\\w{190}", ""),
        shapes(1_500, &"\\\\c".repeat(230), "i"),
    ] {
        let many = refused(many);
        assert!(many.contains("200 MB together"), "{many}");
    }
}
