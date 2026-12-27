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

const ROOMS: &str = "@prefix fm: <urn:fm:> . @prefix ex: <urn:room:> .
    ex:D1 fm:from ex:A101 ; fm:to ex:A102 ; fm:lengthM 5 .
    ex:D2 fm:from ex:A102 ; fm:to ex:A103 ; fm:lengthM 7 ; fm:stairs true .
    ex:D3 fm:from ex:B201 ; fm:to ex:B202 ; fm:lengthM 3 .";

fn rooms() -> Engine {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ROOMS.as_bytes()).unwrap();
    // A second question must not find the first answer without its reasons.
    engine.set_result_cache(1 << 20);
    engine
}

/// A route with `call` as its parameters, over the doors, whose length is `length`.
fn route(call: &str, length: &str) -> String {
    format!(
        "PREFIX fm: <urn:fm:> PREFIX r: <urn:room:>
         PREFIX tt: <http://w3id.org/tripletrail/fn#> PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
         SELECT ?node ?m {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
           [] {call} ; pgr:node ?node ; pgr:agg_cost ?m .
           {{ SELECT ?id ?source ?target ?cost ?c_stairs {{
               ?id fm:from ?source ; fm:to ?target ; {length} ?cost
               OPTIONAL {{ ?id fm:stairs ?c_stairs }} }} }} }} }}"
    )
}

fn dijkstra(start: &str, end: &str, more: &str) -> String {
    let call =
        format!("tt:function pgr:pgr_dijkstra ; pgr:start_vid {start} ; pgr:end_vid {end} {more}");
    route(&call, "fm:lengthM")
}

#[test]
fn a_route_without_rows_says_which_of_its_vertices_is_not_in_the_network() {
    let engine = rooms();
    let both = "; pgr:directed false";
    assert!(why(&engine, &dijkstra("r:A101", "r:A103", both)).has_results);
    for _ in 0..2 {
        let (kind, message, _, examples) = hint(&engine, &dijkstra("r:A999", "r:A103", both));
        assert_eq!(kind, "start-not-in-network");
        assert!(message.starts_with("The start <urn:room:A999> is not in the network"));
        assert_eq!(examples.len(), 3, "{examples:?}");
        assert!(examples.iter().all(|e| e.starts_with("<urn:room:")));
    }
    let (kind, message, ..) = hint(&engine, &dijkstra("r:A101", "r:A999", both));
    assert_eq!(kind, "end-not-in-network", "{message}");
    let two = why(&engine, &dijkstra("r:A998", "r:A999", both));
    let kinds: Vec<_> = two.hints.iter().map(|h| h.kind).collect();
    assert_eq!(kinds, ["start-not-in-network", "end-not-in-network"]);
    let (_, message, ..) = hint(&engine, &dijkstra("r:A998, r:A999", "r:A103", both));
    assert!(message.contains("(nor 1 more of the 2 given)"), "{message}");
    // Given by values around the call, and to a function without an end.
    let values = dijkstra("?s", "r:A103", both).replace("[] tt:", "VALUES ?s { r:A999 } [] tt:");
    assert_eq!(hint(&engine, &values).0, "start-not-in-network");
    let near = "tt:function pgr:pgr_drivingDistance ; pgr:start_vid r:A999 ; pgr:distance 9";
    assert_eq!(
        hint(&engine, &route(near, "fm:lengthM")).0,
        "start-not-in-network"
    );
    let via = "tt:function pgr:pgr_dijkstraVia ; pgr:via r:A101, r:A999 ; pgr:directed false";
    assert_eq!(
        hint(&engine, &route(via, "fm:lengthM")).0,
        "via-not-in-network"
    );
}

#[test]
fn a_route_without_rows_says_that_there_is_no_way() {
    let engine = rooms();
    let way = |start, end, more| {
        let (kind, message, ..) = hint(&engine, &dijkstra(start, end, more));
        assert_eq!(kind, "no-way-between", "{message}");
        message
    };
    let message = way("r:A101", "r:B202", "; pgr:directed false");
    assert!(
        message.ends_with("there is no way between them"),
        "{message}"
    );
    let message = way("r:A101", "r:B202", "");
    assert!(
        message.ends_with("there is no way between them"),
        "{message}"
    );
    let message = way("r:A103", "r:A101", "");
    assert!(
        message.contains("in the direction of the edges"),
        "{message}"
    );
    let message = way(
        "r:A101",
        "r:A103",
        "; tt:constraint \"!BOUND(?c_stairs)\" ; pgr:directed false",
    );
    assert!(message.contains("tt:routeBlockers"), "{message}");
    // From a vertex to itself: no rows, as in pgRouting, and nothing is wrong.
    let same = why(&engine, &dijkstra("r:A101", "r:A101", ""));
    assert!(!same.has_results && same.hints.is_empty(), "{same:?}");
}

#[test]
fn a_route_without_edges_says_so_and_why_they_are_none() {
    let engine = rooms();
    let call = "tt:function pgr:pgr_dijkstra ; pgr:start_vid r:A101 ; pgr:end_vid r:A103";
    let found = why(&engine, &route(call, "fm:length"));
    let kinds: Vec<_> = found.hints.iter().map(|h| h.kind).collect();
    assert_eq!(kinds, ["edges-empty", "predicate-unknown"], "{found:#?}");
    assert_eq!(
        found.hints[1].suggestion.as_deref(),
        Some("<urn:fm:lengthM>")
    );
    // A call that can't empty the answer is not the reason.
    let optional = dijkstra("r:A999", "r:A103", "").replace(
        "SERVICE <http://w3id.org/tripletrail/pgr>",
        "?x fm:colour ?y OPTIONAL { SERVICE <http://w3id.org/tripletrail/pgr>",
    ) + "}";
    assert_eq!(hint(&engine, &optional).0, "predicate-unknown");
}
