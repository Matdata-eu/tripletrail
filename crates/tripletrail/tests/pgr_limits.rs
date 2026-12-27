//! What the functions of the pgr service find counts against the query memory, and every one of
//! them stops at the query's timeout. A test file of its own: it relies on the process having
//! no limit of its own, so no test here sets one.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::{CancellationToken, QueryResults};
use std::fmt::Write as _;
use std::time::{Duration, Instant};
use tripletrail::Engine;

const PREFIXES: &str = "PREFIX ex: <http://example.org/> PREFIX tt: <http://w3id.org/tripletrail/fn#> PREFIX pgr: <http://w3id.org/tripletrail/pgr#>";

/// A grid of `n` by `n` vertices, with an edge to the right and down from each.
fn grid(n: usize) -> Engine {
    let mut ttl = String::from("@prefix ex: <http://example.org/> .\n");
    for i in 0..n {
        for j in 0..n {
            for (a, b) in [(i + 1, j), (i, j + 1)] {
                if a < n && b < n {
                    writeln!(
                        ttl,
                        "ex:e{i}_{j}_{a}_{b} ex:from ex:v{i}_{j} ; ex:to ex:v{a}_{b} ; ex:len 1 ."
                    )
                    .unwrap();
                }
            }
        }
    }
    load(&ttl)
}

fn load(ttl: &str) -> Engine {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    engine
}

/// The number of rows of `function` with `parameters`, whose result column is `column`.
fn count(engine: &Engine, function: &str, parameters: &str, column: &str) -> Result<usize, String> {
    let name = if function.contains(':') {
        function.to_owned()
    } else {
        format!("pgr:{function}")
    };
    let query = format!(
        "{PREFIXES} SELECT ?r {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
           [] tt:function {name} ; pgr:directed false ; {parameters} pgr:{column} ?r .
           {{ SELECT ?id ?source ?target ?cost (?cost AS ?c_len) {{ ?id ex:from ?source ; ex:to ?target ; ex:len ?cost }} }} }} }}"
    );
    let QueryResults::Solutions(rows) = engine.query(&query).map_err(|e| e.to_string())? else {
        panic!()
    };
    let mut n = 0;
    for row in rows {
        row.map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok(n)
}

fn too_much(engine: &Engine, function: &str, parameters: &str, column: &str) {
    let started = Instant::now();
    let error = count(engine, function, parameters, column).unwrap_err();
    assert!(
        error.contains("more memory than its limit"),
        "{function}: {error}"
    );
    assert!(started.elapsed() < Duration::from_secs(60), "{function}");
}

#[test]
fn results_count_against_the_query_memory() {
    let engine = grid(30);
    let small = engine.with_query_memory(4 << 20);
    let ends = "pgr:start_vid ex:v0_0 ; pgr:end_vid ex:v29_29 ;";
    too_much(&small, "pgr_hawickCircuits", "", "path_id");
    too_much(&small, "pgr_transitiveClosure", "", "vid");
    too_much(&small, "pgr_floydWarshall", "", "agg_cost");
    too_much(&small, "pgr_johnson", "", "agg_cost");
    let many = format!("{ends} pgr:K 100000000 ;");
    too_much(&small, "pgr_KSP", &many, "path_id");
    too_much(&small, "pgr_turnRestrictedPath", &many, "path_id");
    // The same limit is enough for an answer that fits.
    let few = format!("{ends} pgr:K 3 ;");
    assert_eq!(count(&small, "pgr_KSP", &few, "path_id").unwrap(), 3 * 59);
    assert_eq!(count(&small, "pgr_bridges", "", "edge").unwrap(), 0);
    // Every edge is left out, so each pair has a row for each of its 40 to 58 edges.
    let corner = |from: std::ops::Range<usize>| -> String {
        let all = from.clone().flat_map(|i| from.clone().map(move |j| (i, j)));
        all.map(|(i, j)| format!("ex:v{i}_{j}, ")).collect()
    };
    let blocked = |starts: &str, ends: &str| {
        format!(
            "pgr:start_vid {starts}ex:v0_0 ; pgr:end_vid {ends}ex:v29_29 ; \
             tt:constraint \"?c_len < 1\" ;"
        )
    };
    let every = blocked(&corner(0..5), &corner(25..30));
    too_much(&small, "tt:routeBlockers", &every, "edge");
    let one = blocked("", "");
    assert_eq!(count(&small, "tt:routeBlockers", &one, "edge").unwrap(), 58);
    // And a larger limit for the larger answers: every pair of the 900 vertices.
    let large = engine.with_query_memory(1 << 30);
    assert_eq!(
        count(&large, "pgr_floydWarshall", "", "agg_cost").unwrap(),
        900 * 899
    );
    assert_eq!(
        count(&large, "pgr_transitiveClosure", "", "vid").unwrap(),
        900
    );
}

/// Without a limit there is still one: the default of the id joins, 1 GiB.
#[test]
fn circuits_without_a_limit_end_too() {
    too_much(&grid(9), "pgr_hawickCircuits", "", "path_id");
}

/// The edges at one vertex all follow each other: a row per pair.
#[test]
fn a_line_graph_of_a_hub_counts_too() {
    let mut ttl = String::from("@prefix ex: <http://example.org/> .\n");
    for i in 0..1000 {
        writeln!(ttl, "ex:e{i} ex:from ex:hub ; ex:to ex:v{i} ; ex:len 1 .").unwrap();
    }
    let hub = load(&ttl).with_query_memory(4 << 20);
    too_much(&hub, "pgr_lineGraph", "", "seq");
    too_much(&hub, "pgr_lineGraphFull", "", "seq");
}

#[test]
fn every_function_stops_at_the_timeout() {
    let engine = grid(120).with_query_memory(8 << 30);
    let ends = "pgr:start_vid ex:v0_0 ; pgr:end_vid ex:v119_119 ;";
    for (function, parameters, column) in [
        ("pgr_KSP", format!("{ends} pgr:K 100000000 ;"), "path_id"),
        ("pgr_transitiveClosure", String::new(), "vid"),
        ("pgr_floydWarshall", String::new(), "agg_cost"),
        ("pgr_stoerWagner", String::new(), "mincut"),
    ] {
        // The network is built and kept first, so that the timeout falls in the function.
        count(&engine, "pgr_bridges", "", "edge").unwrap();
        let token = CancellationToken::new();
        let timed = engine.with_cancellation_token(token.clone());
        let started = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(500));
                token.cancel();
            });
            let error = count(&timed, function, &parameters, column).unwrap_err();
            assert!(error.contains("cancelled"), "{function}: {error}");
        });
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{function}: {:?}",
            started.elapsed()
        );
    }
}
