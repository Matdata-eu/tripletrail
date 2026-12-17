//! `COUNT(expr)` counts the rows where `expr` has a value and skips those where it is an error
//! (#1271), as Jena/Fuseki and Oxigraph do: with the default executor and with the evaluator,
//! grouped and not, with and without `DISTINCT`.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIX: &str = "PREFIX ex: <http://ex/>\n";
const EVALUATOR: &str = "#pragma tt.executor spareval\n#pragma tt.id-rewrites off\n";

fn engine() -> Engine {
    let e = Engine::new_tripletrail();
    e.load(
        RdfFormat::Turtle,
        b"@prefix ex: <http://ex/> .
         ex:a ex:g ex:g1 ; ex:v 1, 2, \"x\" .
         ex:b ex:g ex:g1 ; ex:v 2, \"y\" .
         ex:c ex:g ex:g2 ; ex:v \"z\" .
         ex:d ex:g ex:g3 ; ex:v 5 ."
            .as_slice(),
    )
    .unwrap();
    e
}

/// The rows, each its values by name as text (`-` for unbound), sorted.
fn rows(e: &Engine, pragma: &str, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(&format!("{pragma}{PREFIX}{q}")).unwrap() else {
        panic!("not a SELECT")
    };
    let vars = s.variables().to_vec();
    let mut out: Vec<String> = s
        .map(|r| {
            let r = r.unwrap();
            vars.iter()
                .map(|v| match r.get(v) {
                    Some(tripletrail::oxigraph::model::Term::Literal(l)) => l.value().to_owned(),
                    Some(t) => t.to_string(),
                    None => "-".to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

fn check(q: &str, expected: &[&str]) {
    let e = engine();
    assert_eq!(rows(&e, "", q), expected, "default executor: {q}");
    assert_eq!(rows(&e, EVALUATOR, q), expected, "evaluator: {q}");
}

#[test]
fn count_skips_the_rows_its_expression_fails_on() {
    check(
        "SELECT (COUNT(?v + 0) AS ?c) WHERE { ex:a ex:v ?v }",
        &["2"],
    );
    check("SELECT (COUNT(?v + 0) AS ?c) WHERE { ?s ex:v ?v }", &["4"]);
    check(
        "SELECT (COUNT(DISTINCT ?v + 0) AS ?c) WHERE { ?s ex:v ?v }",
        &["3"],
    );
    // A group whose rows all fail counts 0, not unbound.
    check(
        "SELECT ?g (COUNT(?v + 0) AS ?c) (COUNT(DISTINCT ?v * 2) AS ?d) WHERE { ?s ex:g ?g ; ex:v ?v } GROUP BY ?g",
        &[
            "<http://ex/g1> 3 2",
            "<http://ex/g2> 0 0",
            "<http://ex/g3> 1 1",
        ],
    );
    // Beside COUNT of a variable and COUNT(*), which count every row.
    check(
        "SELECT (COUNT(?v + 0) AS ?c) (COUNT(?v) AS ?n) (COUNT(*) AS ?all) WHERE { ?s ex:v ?v }",
        &["4 7 7"],
    );
}
