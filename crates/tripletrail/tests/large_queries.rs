//! Queries of thousands of parts are read and planned in about linear time, and end with the
//! query's timeout.

use std::fmt::Write as _;
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::sparql::QueryResults;

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    let data = many(50, |i| format!("<urn:n{i}> <urn:p> <urn:n{}> . ", i + 1));
    engine.update(&format!("INSERT DATA {{ {data} }}")).unwrap();
    engine
}

/// `n` items made of their number.
fn many(n: usize, item: impl Fn(usize) -> String) -> String {
    (0..n).fold(String::new(), |mut all, i| {
        write!(all, "{}", item(i)).unwrap();
        all
    })
}

/// The number of rows, on a thread with the stack of the server's query threads.
fn rows(engine: &Engine, query: &str) -> Result<usize, String> {
    let (engine, query) = (engine.clone(), query.to_owned());
    std::thread::Builder::new()
        .stack_size(tripletrail::complexity::QUERY_STACK)
        .spawn(move || {
            let QueryResults::Solutions(rows) = engine.query(&query).map_err(|e| e.to_string())?
            else {
                panic!("{query:.80}");
            };
            rows.collect::<Result<Vec<_>, _>>()
                .map(|rows| rows.len())
                .map_err(|e| e.to_string())
        })
        .unwrap()
        .join()
        .unwrap()
}

/// Each took from several seconds to minutes in a release build.
#[test]
fn long_paths_and_many_clauses_are_quick() {
    let engine = engine();
    let bind = |n| many(n, |i| format!("BIND({i} AS ?x{i}) "));
    let lateral = |n| many(n, |i| format!("LATERAL {{ ?s <urn:p> ?x{i} }} "));
    let triples = |n| many(n, |i| format!("?x{i} <urn:p> ?x{} . ", i + 1));
    let path = |n: usize| format!("<urn:p>{}", many(n - 1, |_| "/<urn:p>".to_owned()));
    for (query, answer) in [
        (format!("SELECT * {{ ?s {} ?o }}", path(50)), Some(1)),
        (format!("SELECT * {{ ?s {} ?o }}", path(4_000)), Some(0)),
        (format!("SELECT * {{ {} }}", triples(50)), Some(1)),
        (format!("SELECT * {{ {} }}", triples(4_000)), Some(0)),
        (format!("SELECT * {{ {} }}", bind(3_000)), Some(1)),
        (format!("SELECT * {{ {} }}", bind(50_000)), None),
        (
            format!("SELECT * {{ ?s <urn:p> ?o {} }}", lateral(300)),
            Some(50),
        ),
        (
            format!("SELECT * {{ ?s <urn:p> ?o {} }}", lateral(20_000)),
            None,
        ),
        (
            format!(
                "SELECT {} {{}}",
                many(50_000, |i| format!("({i} AS ?x{i}) "))
            ),
            None,
        ),
    ] {
        let started = Instant::now();
        let given = rows(&engine, &query);
        let took = started.elapsed();
        match answer {
            Some(n) => assert_eq!(given, Ok(n), "{query:.80}"),
            None => {
                let error = given.unwrap_err();
                assert!(error.contains("too large"), "{query:.80}: {error:.200}");
            }
        }
        assert!(took < Duration::from_secs(15), "{query:.80}: {took:?}");
    }
}

/// A variable that has a value already is refused wherever it got it.
#[test]
fn the_variables_in_scope_are_followed() {
    let engine = engine();
    let taken = "already|overrid";
    for (query, refused) in [
        ("BIND(1 AS ?a) BIND(2 AS ?a)", true),
        ("BIND(1 AS ?a) ?a <urn:p> ?b BIND(2 AS ?b)", true),
        (
            "BIND(1 AS ?a) OPTIONAL { ?s <urn:p> ?b } BIND(2 AS ?b)",
            true,
        ),
        ("BIND(1 AS ?a) { ?s <urn:p> ?b } BIND(2 AS ?b)", true),
        ("BIND(1 AS ?a) VALUES ?b { 1 } BIND(2 AS ?b)", true),
        (
            "BIND(1 AS ?a) LATERAL { ?s <urn:p> ?b } BIND(2 AS ?b)",
            true,
        ),
        ("?s <urn:p> ?a LATERAL { BIND(1 AS ?a) }", true),
        (
            "BIND(1 AS ?a) LATERAL { BIND(2 AS ?b) } LATERAL { BIND(1 AS ?b) }",
            true,
        ),
        ("BIND(1 AS ?a) MINUS { ?s <urn:p> ?b } BIND(2 AS ?b)", false),
        (
            "BIND(1 AS ?a) FILTER EXISTS { ?s <urn:p> ?b } BIND(2 AS ?b)",
            false,
        ),
        (
            "BIND(1 AS ?a) { SELECT ?s { ?s <urn:p> ?b } } BIND(2 AS ?b)",
            false,
        ),
        (
            "BIND(1 AS ?a) LATERAL { BIND(2 AS ?b) } BIND(3 AS ?c)",
            false,
        ),
    ] {
        let given = rows(&engine, &format!("SELECT * {{ {query} }}"));
        assert_eq!(given.is_err(), refused, "{query}: {given:?}");
        if let Err(error) = given {
            assert!(
                taken.split('|').any(|word| error.contains(word)),
                "{query}: {error}"
            );
        }
    }
}

/// Each operation of an update counts on its own (#2441): a client that sets a property of many
/// records sends one small operation for each.
#[test]
fn an_update_of_many_small_operations_is_carried_out() {
    let engine = Engine::new_tripletrail();
    let set = |n, value: usize| {
        many(n, |i| {
            format!(
                "DELETE {{ <urn:r{i}> <urn:speed> ?o }} INSERT {{ <urn:r{i}> <urn:speed> {value} }} \
                 WHERE {{ OPTIONAL {{ <urn:r{i}> <urn:speed> ?o }} }} ;\n"
            )
        })
    };
    let update = |text: String| {
        let engine = engine.clone();
        std::thread::Builder::new()
            .stack_size(tripletrail::complexity::QUERY_STACK)
            .spawn(move || engine.update(&text).map_err(|e| e.to_string()))
            .unwrap()
            .join()
            .unwrap()
    };
    // Each operation sees what the ones before it changed, without reading it all again.
    let started = Instant::now();
    update(set(5_000, 1)).unwrap();
    update(set(5_000, 2)).unwrap();
    let took = started.elapsed();
    assert!(took < Duration::from_secs(60), "{took:?}");
    assert_eq!(rows(&engine, "SELECT * { ?r <urn:speed> 2 }"), Ok(5_000));
    assert_eq!(rows(&engine, "SELECT * { ?r <urn:speed> ?s }"), Ok(5_000));
    // One operation over the limit: nothing of the request is carried out.
    let union = many(6_000, |i| format!("{{ <urn:r{i}> <urn:speed> ?o }} UNION "));
    let error = update(format!(
        "{} DELETE {{ ?r <urn:speed> ?o }} WHERE {{ {union} {{}} }}",
        set(1, 3)
    ))
    .unwrap_err();
    assert!(
        error.contains("operation 2") && error.contains("VALUES"),
        "{error}"
    );
    assert_eq!(rows(&engine, "SELECT * { ?r <urn:speed> 3 }"), Ok(0));
}
