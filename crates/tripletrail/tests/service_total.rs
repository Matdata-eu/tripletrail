//! What the built-in services hold counts on one total for the query that calls them: calls that
//! are open together share the query memory, and one that was read gives its part back.

use std::fmt::Write;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = "PREFIX st: <http://w3id.org/tripletrail/st#>
PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
PREFIX path: <http://w3id.org/tripletrail/path#>
PREFIX win: <http://w3id.org/tripletrail/window#>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
";
const NODES: usize = 3_000;
/// More than one call of any service needs, and less than eight.
const MEMORY: usize = 3 << 20;
const TOO_MUCH: &str = "more memory than its limit";

/// A chain.
fn engine() -> Engine {
    let mut nt = String::new();
    for i in 0..NODES {
        let next = i + 1;
        writeln!(nt, "<urn:n{i}> <urn:next> <urn:n{next}> .").unwrap();
        writeln!(nt, "<urn:e{i}> <urn:from> <urn:n{i}> .").unwrap();
        writeln!(nt, "<urn:e{i}> <urn:to> <urn:n{next}> .").unwrap();
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::NTriples, nt.as_bytes()).unwrap();
    engine
}

/// One call of each service, of a few thousand rows, with variables of its own.
fn calls(i: usize) -> [(&'static str, String); 4] {
    let call = |service: &str, inner: String| {
        format!("SERVICE <http://w3id.org/tripletrail/{service}> {{ {inner} }}")
    };
    [
        (
            "st",
            call(
                "st",
                format!(
                    "[] st:function st:ST_SquareGrid ; st:size 1.0 ; st:bounds \
                     \"<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((0 0,60 0,60 60,0 60,0 0))\"^^geo:wktLiteral ; \
                     st:i ?i{i} ; st:geom ?g{i}"
                ),
            ),
        ),
        (
            "pgr",
            call(
                "pgr",
                format!(
                    "[] pgr:function pgr:pgr_drivingDistance ; pgr:start_vid <urn:n0> ; \
                     pgr:distance 100000 ; pgr:node ?n{i} ; pgr:agg_cost ?c{i} . \
                     {{ SELECT ?id ?source ?target (1 AS ?cost) {{ ?id <urn:from> ?source ; <urn:to> ?target }} }}"
                ),
            ),
        ),
        (
            "path",
            call(
                "path",
                format!(
                    "[] path:source <urn:n0> ; path:target <urn:n{NODES}> ; path:predicate <urn:next> ; \
                     path:from ?f{i} ; path:to ?t{i}"
                ),
            ),
        ),
        (
            "window",
            call(
                "window",
                format!(
                    "{{ SELECT ?a{i} ?b{i} {{ ?a{i} <urn:next> ?b{i} }} }} \
                     [] win:orderBy ?a{i} ; win:rowNumber ?r{i}"
                ),
            ),
        ),
    ]
}

/// A variable of each of the [`calls`].
const OUTPUTS: [fn(usize) -> String; 4] = [
    |i| format!("g{i}"),
    |i| format!("n{i}"),
    |i| format!("t{i}"),
    |i| format!("r{i}"),
];

fn rows(engine: &Engine, pattern: &str) -> Result<usize, String> {
    let query = format!("{PREFIXES}SELECT * {{ {pattern} }}");
    let results = engine.query(&query).map_err(|e| format!("{e}"))?;
    let QueryResults::Solutions(solutions) = results else {
        panic!("a SELECT")
    };
    let mut n = 0;
    for s in solutions {
        s.map_err(|e| format!("{e}"))?;
        n += 1;
    }
    Ok(n)
}

#[test]
fn calls_that_are_open_together_share_the_memory() {
    let engine = engine();
    let small = engine.with_query_memory(MEMORY);
    for (service, output) in OUTPUTS.iter().enumerate() {
        let (name, one) = calls(0)[service].clone();
        let n = rows(&engine, &one).unwrap();
        assert!(n >= NODES, "{name}: {n}");
        assert_eq!(rows(&small, &one), Ok(n), "{name}");

        // Each row of a call opens the next one: all of them are held at once.
        let nested: Vec<String> = (0..8)
            .map(|i| format!("{{ SELECT ?{} {{ {} }} }}", output(i), calls(i)[service].1))
            .collect();
        let nested = format!("{{ SELECT * {{ {} }} LIMIT 1 }}", nested.join(" LATERAL "));
        assert_eq!(rows(&engine, &nested), Ok(1), "{name}: {nested}");
        let error = rows(&small, &nested).unwrap_err();
        assert!(error.contains(TOO_MUCH), "{name}: {error}");

        // One after the other, each gives back what it held.
        let after: Vec<String> = (0..12)
            .map(|i| format!("{{ {} }}", calls(i)[service].1))
            .collect();
        assert_eq!(rows(&small, &after.join(" UNION ")), Ok(12 * n), "{name}");

        // So does one that is left after its first row.
        let left = format!(
            "VALUES ?k {{ 1 2 3 4 5 6 7 8 9 10 11 12 }} LATERAL {{ SELECT * {{ {one} }} LIMIT 1 }}"
        );
        assert_eq!(rows(&small, &left), Ok(12), "{name}");
    }
}

/// A call within the sub-select of another one, and an operator's rows, count on the same total.
#[test]
fn a_call_shares_the_memory_with_the_query_around_it() {
    let engine = engine();
    let grid = calls(0)[0].1.clone();
    let needs = |pattern: &str| {
        (1..200)
            .find(
                |kb| match rows(&engine.with_query_memory(kb * (64 << 10)), pattern) {
                    Ok(_) => true,
                    Err(e) => {
                        assert!(e.contains(TOO_MUCH), "{e}");
                        false
                    }
                },
            )
            .unwrap()
    };
    assert_eq!(rows(&engine, &grid), Ok(60 * 60));
    let sorted = format!("{{ SELECT * {{ ?x <urn:next> ?y }} ORDER BY ?y }} LATERAL {{ {grid} }}");
    let sorted = format!("{{ SELECT * {{ {sorted} }} LIMIT 1 }}");
    let (alone, both) = (needs(&grid), needs(&sorted));
    assert!(both > alone, "{both}, alone {alone}");

    // The starts of the outer call are the answer of the inner one.
    let inner = calls(0)[1].1.clone();
    let outer = calls(1)[1]
        .1
        .replace("<urn:n0>", "?n0")
        .replace("100000", "0");
    let outer = outer.replace(
        "SERVICE <http://w3id.org/tripletrail/pgr> {",
        &format!("SERVICE <http://w3id.org/tripletrail/pgr> {{ {{ SELECT ?n0 {{ {inner} }} }}"),
    );
    assert_eq!(rows(&engine, &outer), Ok(NODES + 1));
    let (alone, both) = (needs(&inner), needs(&outer));
    assert!(both > alone, "{both}, alone {alone}");
}
