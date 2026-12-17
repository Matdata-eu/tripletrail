//! Six XSD cast and operator cases where TripleTrail answered differently from Jena 6.4 and
//! Oxigraph 0.5.14 (#1272), under the default executor (ids) and the evaluator alone, on
//! constants and on stored values.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const PREFIX: &str = "PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> PREFIX ex: <urn:ex:> ";
const EVALUATOR: &str = "#pragma tt.executor spareval\n#pragma tt.id-rewrites off\n";

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
               <urn:ex:a> <urn:ex:int> " 12 " ;
                 <urn:ex:byte> "300"^^xsd:byte , "12"^^xsd:byte ;
                 <urn:ex:t> true ; <urn:ex:f> false ;
                 <urn:ex:inf> "infinity" , "INF" , "-INF" , "NaN" , "+INF" ;
                 <urn:ex:md> "--02-29" ;
                 <urn:ex:one> 1 ; <urn:ex:zero> 0 ."#
                .as_bytes(),
        )
        .unwrap();
    engine
}

/// The values of `?r`, "-" for unbound, sorted, under each executor; both must agree.
fn column(engine: &Engine, query: &str) -> Vec<String> {
    let run = |q: String| {
        let QueryResults::Solutions(s) = engine.query(&q).unwrap() else {
            panic!()
        };
        let mut rows: Vec<String> = s
            .map(|row| row.unwrap().get("r").map_or("-".into(), |t| t.to_string()))
            .collect();
        rows.sort();
        rows
    };
    let ids = run(format!("{PREFIX}{query}"));
    let evaluator = run(format!("{EVALUATOR}{PREFIX}{query}"));
    assert_eq!(ids, evaluator, "the executors disagree on {query}");
    ids
}

const INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";
const BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";

fn typed(value: &str, datatype: &str) -> String {
    format!("\"{value}\"^^<{datatype}>")
}

#[test]
fn casts_collapse_whitespace() {
    let e = engine();
    assert_eq!(
        column(&e, r#"SELECT (xsd:integer(" 12 ") AS ?r) {}"#),
        [typed("12", INTEGER)]
    );
    assert_eq!(
        column(&e, "SELECT (xsd:integer(?v) AS ?r) { ex:a ex:int ?v }"),
        [typed("12", INTEGER)]
    );
}

#[test]
fn an_ill_typed_derived_integer_is_an_error() {
    let e = engine();
    assert_eq!(
        column(&e, r#"SELECT (("300"^^xsd:byte + 0) AS ?r) {}"#),
        ["-"]
    );
    assert_eq!(
        column(&e, "SELECT ((?v + 0) AS ?r) { ex:a ex:byte ?v }"),
        [typed("12", INTEGER), "-".to_owned()]
    );
    // The statistical aggregates read it as no number either.
    assert_eq!(
        column(
            &e,
            "SELECT (<http://w3id.org/tripletrail/fn#median>(?v) AS ?r) { ex:a ex:byte ?v }"
        ),
        ["-"]
    );
}

#[test]
fn booleans_compare() {
    let e = engine();
    assert_eq!(
        column(&e, "SELECT ((false < true) AS ?r) {}"),
        [typed("true", BOOLEAN)]
    );
    assert_eq!(
        column(&e, "SELECT ((?f < ?t) AS ?r) { ex:a ex:f ?f ; ex:t ?t }"),
        [typed("true", BOOLEAN)]
    );
    assert_eq!(
        column(&e, "SELECT ((?t >= ?f) AS ?r) { ex:a ex:f ?f ; ex:t ?t }"),
        [typed("true", BOOLEAN)]
    );
}

#[test]
fn only_inf_and_nan_spell_special_doubles() {
    let e = engine();
    assert_eq!(
        column(&e, r#"SELECT (xsd:double("infinity") AS ?r) {}"#),
        ["-"]
    );
    assert_eq!(
        column(&e, "SELECT (STR(xsd:double(?v)) AS ?r) { ex:a ex:inf ?v }"),
        ["\"+INF\"", "\"-INF\"", "\"INF\"", "\"NaN\"", "-"]
    );
}

#[test]
fn february_29_is_a_month_day() {
    let e = engine();
    assert_eq!(
        column(&e, r#"SELECT (STR(xsd:gMonthDay("--02-29")) AS ?r) {}"#),
        ["\"--02-29\""]
    );
    assert_eq!(
        column(
            &e,
            "SELECT (STR(xsd:gMonthDay(?v)) AS ?r) { ex:a ex:md ?v }"
        ),
        ["\"--02-29\""]
    );
}

#[test]
fn an_empty_in_is_false_without_its_left_side() {
    let e = engine();
    assert_eq!(
        column(&e, "SELECT (((1/0) IN ()) AS ?r) {}"),
        [typed("false", BOOLEAN)]
    );
    assert_eq!(
        column(
            &e,
            "SELECT (((?o/?z) IN ()) AS ?r) { ex:a ex:one ?o ; ex:zero ?z }"
        ),
        [typed("false", BOOLEAN)]
    );
    assert_eq!(
        column(
            &e,
            "SELECT (((?o/?z) NOT IN ()) AS ?r) { ex:a ex:one ?o ; ex:zero ?z }"
        ),
        [typed("true", BOOLEAN)]
    );
}
