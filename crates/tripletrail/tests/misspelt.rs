//! Misspelt TripleTrail functions and property functions are refused with the nearest name
//! (#723).

use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::{Engine, Error};

const PREFIXES: &str = "PREFIX tt: <http://w3id.org/tripletrail/fn#> \
    PREFIX st: <http://w3id.org/tripletrail/st#> \
    PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> ";

fn engine() -> Engine {
    let e = Engine::new_tripletrail();
    e.load(
        RdfFormat::Turtle,
        br#"@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            @prefix tt: <http://w3id.org/tripletrail/fn#> .
            <http://example.com/s> rdfs:label "abc" ; tt:note "kept" ."#
            .as_slice(),
    )
    .unwrap();
    e
}

fn refused(e: &Engine, q: &str) -> String {
    match e.query(&format!("{PREFIXES}{q}")) {
        Err(Error::Request(m)) => m,
        Err(other) => panic!("{q}: {other:?}"),
        Ok(_) => panic!("{q}: answered"),
    }
}

fn rows(e: &Engine, q: &str) -> usize {
    let QueryResults::Solutions(s) = e.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!()
    };
    s.count()
}

#[test]
fn a_misspelt_property_function_names_the_nearest_one() {
    let e = engine();
    let m = refused(&e, r#"SELECT * WHERE { ?s tt:serach "abc" }"#);
    assert!(
        m.contains("tt:serach") && m.contains("did you mean tt:search?"),
        "{m}"
    );
    assert_eq!(rows(&e, r#"SELECT * WHERE { ?s tt:search "abc" }"#), 1);
}

#[test]
fn a_misspelt_function_names_the_nearest_one() {
    let e = engine();
    let m = refused(
        &e,
        r#"SELECT ?x WHERE { BIND(tt:cosin("[1, 0]", "[1, 0]") AS ?x) }"#,
    );
    assert!(m.contains("did you mean tt:cosine?"), "{m}");
    let m = refused(
        &e,
        r#"SELECT ?x WHERE { FILTER(EXISTS { BIND(tt:Levenshtein("a", "b") AS ?x) }) }"#,
    );
    assert!(m.contains("did you mean tt:levenshtein?"), "{m}");
    let m = refused(&e, r#"SELECT ?x WHERE { BIND(tt:nothingLikeIt(1) AS ?x) }"#);
    assert!(m.contains("no function tt:nothingLikeIt"), "{m}");
    assert_eq!(
        rows(
            &e,
            r#"SELECT ?x WHERE { BIND(tt:cosine("[1, 0]", "[1, 0]") AS ?x) }"#
        ),
        1
    );
}

#[test]
fn a_tt_predicate_of_the_data_still_matches() {
    let e = engine();
    assert_eq!(rows(&e, r#"SELECT * WHERE { ?s tt:note ?n }"#), 1);
    assert_eq!(rows(&e, r#"SELECT * WHERE { ?s tt:note+ ?n }"#), 1);
}

#[test]
fn an_update_with_a_misspelt_property_function_is_refused() {
    let e = engine();
    let update = format!(
        "{PREFIXES}INSERT {{ ?s rdfs:comment \"found\" }} WHERE {{ ?s tt:serach \"abc\" }}"
    );
    match e.update(&update) {
        Err(Error::Request(m)) => assert!(m.contains("did you mean tt:search?"), "{m}"),
        other => panic!("{other:?}"),
    }
    // Writing a tt: predicate as data is left alone, and the right name works.
    e.update(&format!(
        "{PREFIXES}INSERT {{ ?s tt:remark \"x\" }} WHERE {{ ?s tt:search \"abc\" }}"
    ))
    .unwrap();
    assert_eq!(rows(&e, r#"SELECT * WHERE { ?s tt:remark ?r }"#), 1);
}

/// A predicate an earlier operation of the same request writes is data by the time a later
/// one reads it.
#[test]
fn a_predicate_written_earlier_in_the_request_is_data() {
    let e = engine();
    e.update(&format!(
        "{PREFIXES}INSERT DATA {{ <urn:a> tt:fresh \"x\" }} ; \
         INSERT {{ ?s rdfs:comment \"y\" }} WHERE {{ ?s tt:fresh ?r }}"
    ))
    .unwrap();
    assert_eq!(
        rows(&e, r#"SELECT * WHERE { <urn:a> rdfs:comment "y" }"#),
        1
    );
    e.update(&format!(
        "{PREFIXES}INSERT {{ ?s tt:later ?l }} WHERE {{ ?s rdfs:label ?l }} ; \
         INSERT {{ ?s rdfs:comment \"z\" }} WHERE {{ ?s tt:later ?l }}"
    ))
    .unwrap();
    assert_eq!(rows(&e, r#"SELECT * WHERE { ?s rdfs:comment "z" }"#), 1);
}
