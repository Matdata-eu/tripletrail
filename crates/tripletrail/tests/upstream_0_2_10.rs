//! The fixes of spareval 0.2.10 and sparopt 0.3.10 (#1340) in the vendored copies, under the
//! default executor (ids) and the evaluator alone. Casts that collapse whitespace and `<` on
//! booleans came with #1272 (`tests/xsd_operators.rs`).

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const PREFIX: &str = "PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> PREFIX ex: <urn:ex:> ";
const EVALUATOR: &str = "#pragma tt.executor spareval\n#pragma tt.id-rewrites off\n";

/// The rows of `vars`, in order, under each executor; both must agree.
fn rows(engine: &Engine, query: &str, vars: &[&str], sorted: bool) -> Vec<Vec<String>> {
    let run = |q: String| {
        let QueryResults::Solutions(s) = engine.query(&q).unwrap() else {
            panic!()
        };
        let mut rows: Vec<Vec<String>> = s
            .map(|row| {
                let row = row.unwrap();
                vars.iter()
                    .map(|v| row.get(*v).map_or("-".into(), |t| t.to_string()))
                    .collect()
            })
            .collect();
        if sorted {
            rows.sort();
        }
        rows
    };
    let ids = run(format!("{PREFIX}{query}"));
    let evaluator = run(format!("{EVALUATOR}{PREFIX}{query}"));
    assert_eq!(ids, evaluator, "the executors disagree on {query}");
    ids
}

/// sparopt 0.3.10: `+` keeps its operands in order. The optimizer ordered them by hash, as
/// for a commutative operator, but a date-time plus a duration is not one: the other way
/// round it is an error.
#[test]
fn a_sum_keeps_its_operands_in_order() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            br#"@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
               <urn:ex:a> <urn:ex:at> "2024-01-31T10:00:00Z"^^xsd:dateTime ;
                 <urn:ex:for> "P1D"^^xsd:dayTimeDuration ."#
                .as_slice(),
        )
        .unwrap();
    let want = "\"2024-02-01T10:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime>";
    // Whichever names the variables have, so whichever way their hashes order them.
    for (a, b) in [
        ("a", "b"),
        ("b", "a"),
        ("d", "p"),
        ("start", "length"),
        ("x", "y"),
        ("t", "dt"),
    ] {
        let q = format!("SELECT ?r {{ ex:a ex:at ?{a} ; ex:for ?{b} BIND(?{a} + ?{b} AS ?r) }}");
        assert_eq!(rows(&engine, &q, &["r"], true), [[want]], "{q}");
        let q = format!(
            "SELECT ?r {{ VALUES (?{a} ?{b}) {{ (\"2024-01-31T10:00:00Z\"^^xsd:dateTime \"P1D\"^^xsd:dayTimeDuration) }} BIND(?{a} + ?{b} AS ?r) }}"
        );
        assert_eq!(rows(&engine, &q, &["r"], true), [[want]], "{q}");
    }
}

/// spareval 0.2.10: `ORDER BY` is an order that `<` agrees with: whenever `?a < ?b`, `?a`
/// sorts first, for numbers of every type (exact decimals beside doubles), booleans, date-times
/// with and without a timezone, dates and durations.
#[test]
fn order_by_agrees_with_less_than() {
    let values = [
        "1",
        "1.0",
        "0.1",
        "\"0.1\"^^xsd:double",
        "\"0.1\"^^xsd:float",
        "\"0.100000000000000001\"^^xsd:decimal",
        "\"0.10000000000000000555\"^^xsd:decimal",
        "\"9007199254740993\"^^xsd:integer",
        "\"9007199254740992\"^^xsd:double",
        "\"1e-320\"^^xsd:double",
        "\"-0.0\"^^xsd:double",
        "\"INF\"^^xsd:double",
        "\"-INF\"^^xsd:double",
        "\"NaN\"^^xsd:double",
        "-3",
        "2.5",
        "true",
        "false",
        "\"2024-01-05T10:00:00Z\"^^xsd:dateTime",
        "\"2024-01-05T10:00:00\"^^xsd:dateTime",
        "\"2024-01-05T11:00:00+02:00\"^^xsd:dateTime",
        "\"2024-01-04T10:00:00-14:00\"^^xsd:dateTime",
        "\"2024-01-06T10:00:00\"^^xsd:dateTime",
        "\"2024-01-05\"^^xsd:date",
        "\"2024-01-05Z\"^^xsd:date",
        "\"2024-01-07+14:00\"^^xsd:date",
        "\"P1M\"^^xsd:duration",
        "\"P30D\"^^xsd:duration",
        "\"P1Y\"^^xsd:yearMonthDuration",
        "\"P13M\"^^xsd:yearMonthDuration",
        "\"PT36H\"^^xsd:dayTimeDuration",
        "\"P1D\"^^xsd:dayTimeDuration",
        "\"-P1D\"^^xsd:dayTimeDuration",
        "\"PT0S\"^^xsd:dayTimeDuration",
        "\"a\"",
        "\"B\"",
        "\"a\"@en",
        "\"10:00:00\"^^xsd:time",
        "\"09:00:00Z\"^^xsd:time",
    ];
    let mut ttl = String::from("@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n");
    for (i, v) in values.iter().enumerate() {
        ttl += &format!("<urn:ex:s{i}> <urn:ex:v> {v} .\n");
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let order: Vec<String> = rows(
        &engine,
        "SELECT ?s { ?s ex:v ?v } ORDER BY ?v ?s",
        &["s"],
        false,
    )
    .into_iter()
    .map(|r| r[0].clone())
    .collect();
    let at = |s: &str| order.iter().position(|o| o == s).unwrap();
    let less = rows(
        &engine,
        "SELECT ?a ?b { ?a ex:v ?x . ?b ex:v ?y FILTER(?x < ?y) }",
        &["a", "b"],
        true,
    );
    assert!(less.len() > 100, "{}", less.len());
    let wrong: Vec<String> = less
        .iter()
        .filter(|r| at(&r[0]) > at(&r[1]))
        .map(|r| {
            let v = |s: &str| {
                values[s
                    .trim_start_matches("<urn:ex:s")
                    .trim_end_matches('>')
                    .parse::<usize>()
                    .unwrap()]
            };
            format!("{} < {}", v(&r[0]), v(&r[1]))
        })
        .collect();
    assert!(wrong.is_empty(), "sorted the other way: {wrong:#?}");
}
