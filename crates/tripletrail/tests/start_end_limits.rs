//! Start and end values that come from two lists: a call with many of both keeps to the query
//! memory and stops with its query, in the `pgr` service and in the `path` service. A test file of
//! its own: it looks at the memory of the process.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::{CancellationToken, QueryResults};
use std::fmt::Write as _;
use std::time::{Duration, Instant};
use tripletrail::Engine;

/// A ring of `n` vertices.
fn ring(n: usize) -> Engine {
    let mut ttl = String::new();
    for i in 0..n {
        let next = (i + 1) % n;
        writeln!(
            ttl,
            "<urn:e{i}> <urn:from> <urn:v{i}> ; <urn:to> <urn:v{next}> ; <urn:len> 1 . \
             <urn:v{i}> <urn:next> <urn:v{next}> ; a <urn:V> ."
        )
        .unwrap();
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    engine
}

/// How the values of a variable are given: `n` of them.
fn values(variable: &str, n: usize, block: bool) -> String {
    if block {
        let names: String = (0..n).map(|i| format!("<urn:v{i}> ")).collect();
        format!("VALUES ?{variable} {{ {names} }}")
    } else {
        format!("{{ SELECT ?{variable} {{ ?{variable} a <urn:V> }} LIMIT {n} }}")
    }
}

const EDGES: &str = "{ SELECT ?id ?source ?target ?cost { ?id <urn:from> ?source ; <urn:to> ?target ; <urn:len> ?cost } }";

fn pgr(function: &str, bound: &str) -> String {
    format!(
        "PREFIX tt: <http://w3id.org/tripletrail/fn#> PREFIX pgr: <http://w3id.org/tripletrail/pgr#> \
         SELECT * {{ SERVICE <http://w3id.org/tripletrail/pgr> {{ [] tt:function pgr:{function} ; \
         pgr:directed true ; pgr:start_vid ?s ; pgr:end_vid ?t ; pgr:agg_cost ?r . {EDGES} {bound} }} }}"
    )
}

fn path(bound: &str) -> String {
    format!(
        "PREFIX path: <http://w3id.org/tripletrail/path#> \
         SELECT * {{ SERVICE <http://w3id.org/tripletrail/path> {{ [] path:source ?s ; \
         path:target ?t ; path:predicate <urn:next> ; path:length ?r . {bound} }} }}"
    )
}

/// The rows, each as its sorted bindings.
fn rows(engine: &Engine, query: &str) -> Result<Vec<String>, String> {
    let QueryResults::Solutions(solutions) = engine.query(query).map_err(|e| e.to_string())? else {
        panic!()
    };
    let mut out = Vec::new();
    for row in solutions {
        let row = row.map_err(|e| e.to_string())?;
        let mut names: Vec<String> = row.iter().map(|(v, t)| format!("{v}={t}")).collect();
        names.sort();
        out.push(names.join(" "));
    }
    out.sort();
    Ok(out)
}

/// The most memory this process has had, in MiB.
#[cfg(target_os = "linux")]
fn peak() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    let kib: usize = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    kib / 1024
}
#[cfg(not(target_os = "linux"))]
fn peak() -> usize {
    0
}

/// How much higher the peak is than `before`. The kernel's figure may go down by a page or two.
fn more_than(before: usize) -> usize {
    peak().saturating_sub(before)
}

/// One test, as it looks at the memory of this process.
#[test]
fn many_starts_and_ends_keep_to_the_limits() {
    let engine = ring(3_000);

    // Two lists answer as one list of all their pairs, with the values beside them.
    let lists = "VALUES (?s ?a) { (<urn:v0> 1) (<urn:v0> 2) (<urn:v5> 3) } \
                 VALUES (?t ?b) { (<urn:v7> 4) (<urn:v9> 5) (<urn:v9> 5) }";
    let mut pairs = String::from("VALUES (?s ?a ?t ?b) {");
    for start in ["<urn:v0> 1", "<urn:v0> 2", "<urn:v5> 3"] {
        for end in ["<urn:v7> 4", "<urn:v9> 5", "<urn:v9> 5"] {
            write!(pairs, " ({start} {end})").unwrap();
        }
    }
    pairs.push('}');
    for query in [
        &|b: &str| pgr("pgr_dijkstraCost", b),
        &path as &dyn Fn(&str) -> String,
    ] {
        let answer = rows(&engine, &query(lists)).unwrap();
        assert_eq!(answer.len(), 9);
        assert_eq!(answer, rows(&engine, &query(&pairs)).unwrap());
        // A third list with a variable of both keeps only its own pairs.
        let chosen = format!("{lists} VALUES (?a ?t) {{ (1 <urn:v7>) (3 <urn:v9>) }}");
        let chosen = rows(&engine, &query(&chosen)).unwrap();
        assert_eq!(chosen.len(), 3, "{chosen:?}");
        // An empty list has no pairs.
        let none = "VALUES ?s { <urn:v0> } VALUES ?t { }";
        assert!(rows(&engine, &query(none)).unwrap().is_empty());
    }

    let before = peak();
    let bounds = [true, false].map(|block| {
        format!(
            "{} {}",
            values("s", 3_000, block),
            values("t", 3_000, block)
        )
    });
    let queries: Vec<String> = bounds
        .iter()
        .flat_map(|bound| {
            [
                pgr("pgr_dijkstraCost", bound),
                pgr("pgr_dijkstra", bound),
                pgr("pgr_bellmanFord", bound),
                path(bound),
            ]
        })
        .collect();
    let small = engine.with_query_memory(20 << 20);
    for query in &queries {
        let started = Instant::now();
        let error = rows(&small, query).unwrap_err();
        assert!(error.contains("more memory than its limit"), "{error}");
        let more = more_than(before);
        assert!(more < 150, "{more} MiB more: {query:.300}");
        assert!(started.elapsed() < Duration::from_secs(60), "{query:.300}");
    }
    for query in queries {
        let token = CancellationToken::new();
        let timed = engine
            .with_query_memory(200 << 20)
            .with_cancellation_token(token.clone());
        let asked = std::thread::spawn(move || rows(&timed, &query).map(|rows| rows.len()));
        std::thread::sleep(Duration::from_millis(300));
        token.cancel();
        let cancelled = Instant::now();
        let ended = asked.join().unwrap();
        assert!(ended.is_err(), "{ended:?}");
        let late = cancelled.elapsed();
        assert!(late < Duration::from_secs(3), "{late:?}");
    }
}
