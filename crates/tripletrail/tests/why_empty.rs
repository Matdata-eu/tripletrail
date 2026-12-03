//! Why a query has no results (#724): one query per cause on the user guide's sample data,
//! each with the hint it gets.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::why_empty::{Explanation, explain};

const PREFIXES: &str = "PREFIX ex: <https://example.org/rail#>\n\
    PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>\n";

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    let data = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/guide/data/network.ttl"
    ))
    .unwrap();
    engine.load(RdfFormat::Turtle, data.as_slice()).unwrap();
    engine
        .load(
            RdfFormat::TriG,
            &b"<urn:owners> { <https://example.org/rail#S01> <https://example.org/rail#owner> \"Infrabel\" }"[..],
        )
        .unwrap();
    engine
}

fn why(engine: &Engine, query: &str) -> Explanation {
    let mut run = |text: &str| -> Result<Vec<Vec<Option<_>>>, String> {
        let QueryResults::Solutions(rows) = engine.query(text).map_err(|e| e.to_string())? else {
            return Err("not a SELECT".to_owned());
        };
        rows.map(|r| r.map(|r| r.values().to_vec()).map_err(|e| e.to_string()))
            .collect()
    };
    explain(&format!("{PREFIXES}{query}"), None, &mut run).unwrap()
}

/// The one hint of `query`: its kind, message and suggestion.
fn hint(engine: &Engine, query: &str) -> (&'static str, String, Option<String>, Vec<String>) {
    let found = why(engine, query);
    assert!(!found.has_results, "{query}");
    assert_eq!(found.hints.len(), 1, "{query}: {:#?}", found.hints);
    let h = found.hints.into_iter().next().unwrap();
    (h.kind, h.message, h.suggestion, h.examples)
}

#[test]
fn a_query_with_results_has_nothing_to_explain() {
    let found = why(&engine(), "SELECT ?s { ?s a ex:Station }");
    assert!(found.has_results && found.hints.is_empty());
}

#[test]
fn a_predicate_in_another_case_or_namespace_is_named() {
    let engine = engine();
    let (kind, message, suggestion, _) = hint(&engine, "SELECT ?s { ?s ex:maxspeed ?v }");
    assert_eq!(kind, "predicate-unknown");
    assert_eq!(
        suggestion.as_deref(),
        Some("<https://example.org/rail#maxSpeed>"),
        "{message}"
    );
    let (_, _, suggestion, _) = hint(
        &engine,
        "SELECT ?s { ?s <http://schema.org/label> \"Leuven\" }",
    );
    assert_eq!(
        suggestion.as_deref(),
        Some("<http://www.w3.org/2000/01/rdf-schema#label>")
    );
    let (kind, _, suggestion, _) = hint(&engine, "SELECT ?s { ?s ex:colour ?c }");
    assert_eq!((kind, suggestion), ("predicate-unknown", None));
}

#[test]
fn a_predicate_only_in_a_named_graph_is_found_there() {
    let (kind, message, _, examples) = hint(&engine(), "SELECT ?o { ?s ex:owner ?o }");
    assert_eq!(kind, "predicate-other-graph", "{message}");
    assert_eq!(examples, ["<urn:owners>"]);
    // Asked in a graph, it is found.
    assert!(why(&engine(), "SELECT ?o { GRAPH ?g { ?s ex:owner ?o } }").has_results);
}

#[test]
fn a_literal_of_another_type_or_language_is_shown() {
    let engine = engine();
    let (kind, _, suggestion, _) = hint(&engine, "SELECT ?s { ?s ex:maxSpeed \"160\" }");
    assert_eq!(kind, "literal-type");
    assert_eq!(
        suggestion.as_deref(),
        Some("\"160\"^^<http://www.w3.org/2001/XMLSchema#integer>")
    );
    let (kind, _, suggestion, _) = hint(&engine, "SELECT ?s { ?s rdfs:label \"Leuven\"@en }");
    assert_eq!(kind, "literal-language");
    assert_eq!(suggestion.as_deref(), Some("\"Leuven\""));
    // A value the data doesn't have: what its values look like.
    let (kind, _, _, examples) = hint(&engine, "SELECT ?s { ?s ex:code \"XYZ\" }");
    assert_eq!(kind, "object-not-found");
    assert_eq!(examples.len(), 3);
}

#[test]
fn swapped_subject_and_object_are_noticed() {
    let (kind, _, suggestion, _) = hint(&engine(), "SELECT ?s { ex:BXN ex:from ?s }");
    assert_eq!(kind, "swapped");
    assert_eq!(
        suggestion.as_deref(),
        Some("?s <https://example.org/rail#from> <https://example.org/rail#BXN>")
    );
}

#[test]
fn patterns_that_match_apart_but_not_together_name_their_join() {
    let (kind, message, _, examples) = hint(
        &engine(),
        "SELECT ?s ?st { ?s ex:line ?l . ?st ex:code ?l }",
    );
    assert_eq!(kind, "join-empty");
    assert!(message.contains("?l"), "{message}");
    assert_eq!(examples.len(), 2, "{examples:?}");
}

#[test]
fn a_filter_that_is_never_true_is_named() {
    let engine = engine();
    let (kind, message, _, _) = hint(
        &engine,
        "SELECT ?s { ?s ex:maxSpeed ?v FILTER(?v > 100 && ?v > 500) }",
    );
    assert_eq!(kind, "filter-never-true");
    assert!(
        message.contains("500") && !message.contains("100"),
        "{message}"
    );
    let (_, message, _, _) = hint(
        &engine,
        "SELECT ?s { ?s ex:maxSpeed ?v FILTER(?v > 100 && ?v < 60) }",
    );
    assert!(message.contains("never all together"), "{message}");
}

#[test]
fn a_having_condition_names_its_aggregate() {
    let (kind, message, _, _) = hint(
        &engine(),
        "SELECT ?l (COUNT(?s) AS ?n) { ?s ex:line ?l } GROUP BY ?l HAVING (COUNT(?s) > 50)",
    );
    assert_eq!(kind, "filter-never-true");
    assert!(
        message.contains("HAVING") && message.contains("HAVING (COUNT(?s) >"),
        "{message}"
    );
}

#[test]
fn a_pattern_with_a_variable_predicate_is_the_cause_not_the_join() {
    let (kind, message, _, _) = hint(
        &engine(),
        "SELECT ?s { ?s a ex:Station . ?s ?p \"nothing\" }",
    );
    assert_eq!(kind, "object-not-found");
    assert!(message.contains("\"nothing\""), "{message}");
}

/// A probe that only adds detail and fails (a timeout on a large dataset) leaves the detail
/// out; the finding stays.
#[test]
fn a_failing_detail_probe_keeps_the_finding() {
    let engine = engine();
    let explain_failing = |query: &str, fails: &dyn Fn(&str) -> bool| {
        let mut run = |text: &str| -> Result<Vec<Vec<Option<_>>>, String> {
            if fails(text) {
                return Err("timed out".to_owned());
            }
            let QueryResults::Solutions(rows) = engine.query(text).map_err(|e| e.to_string())?
            else {
                return Err("not a SELECT".to_owned());
            };
            rows.map(|r| r.map(|r| r.values().to_vec()).map_err(|e| e.to_string()))
                .collect()
        };
        explain(&format!("{PREFIXES}{query}"), None, &mut run)
            .unwrap()
            .hints
    };
    // The predicates probe for the nearest name.
    let hints = explain_failing("SELECT ?s { ?s ex:maxspeed ?v }", &|t| t.contains("?q"));
    assert_eq!(hints.len(), 1);
    assert_eq!(
        (hints[0].kind, &hints[0].suggestion),
        ("predicate-unknown", &None)
    );
    // The literal's text scan: on to the next rule.
    let hints = explain_failing("SELECT ?s { ?s ex:maxSpeed \"160\" }", &|t| {
        t.contains("STR(")
    });
    assert_eq!(hints.len(), 1);
    assert_eq!(hints[0].kind, "object-not-found");
    // The examples.
    let hints = explain_failing("SELECT ?s { ?s ex:code \"XYZ\" }", &|t| {
        t.contains("SELECT DISTINCT ?o") && !t.contains("STR(")
    });
    assert_eq!(hints.len(), 1);
    assert_eq!(
        (hints[0].kind, hints[0].examples.len()),
        ("object-not-found", 0)
    );
}

#[test]
fn a_relative_iri_needs_a_base_as_the_query_does() {
    let mut run = |_: &str| -> Result<Vec<Vec<Option<_>>>, String> { Ok(Vec::new()) };
    assert!(explain("SELECT ?s { ?s <p> ?o }", None, &mut run).is_err());
}
