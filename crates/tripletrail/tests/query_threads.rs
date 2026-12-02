//! Spatial joins, geometry passes and aggregates run on the query pool that
//! `--query-threads` sizes (#728): with one thread a query starts no thread, and with more,
//! queries together use the pool's threads and start none of their own.
//!
//! One test in its own binary: the setting and the pool are the process's. Threads are
//! seen as the entries of `/proc/self/task`, sampled while the queries run.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::store::par;

const PREFIXES: &str = "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
    PREFIX geof: <http://www.opengis.net/def/function/geosparql/> \
    PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/> PREFIX ex: <http://ex/> ";

/// A distance join over every pair, a spatial join against a constant and an aggregate of
/// geometry measures: the queries of the issue.
const QUERIES: [&str; 3] = [
    "SELECT (COUNT(*) AS ?n) { ?a a ex:A ; geo:hasGeometry/geo:asWKT ?wa . \
     ?b a ex:B ; geo:hasGeometry/geo:asWKT ?wb . \
     FILTER(geof:distance(?wa, ?wb, uom:metre) < 100) }",
    "SELECT (COUNT(*) AS ?n) { ?a geo:hasGeometry/geo:asWKT ?wa . \
     FILTER(geof:sfIntersects(?wa, \"POLYGON((4.3 50.8, 4.4 50.8, 4.4 50.9, 4.3 50.9, 4.3 50.8))\"^^geo:wktLiteral)) }",
    "SELECT (SUM(geof:area(geof:buffer(?wa, 10, uom:metre))) AS ?n) { ?a a ex:A ; geo:hasGeometry/geo:asWKT ?wa }",
];

/// 6,000 points of class A and 6,000 of B, near Brussels.
fn engine() -> Engine {
    let mut data = String::new();
    for i in 0..12_000 {
        let class = if i % 2 == 0 { "A" } else { "B" };
        let x = 4.3 + (i * 7919 % 10_007) as f64 * 1e-5;
        let y = 50.8 + (i * 104_729 % 10_009) as f64 * 1e-5;
        writeln!(
            data,
            "<http://ex/f{i}> a <http://ex/{class}> ; <http://www.opengis.net/ont/geosparql#hasGeometry> <http://ex/g{i}> . \
             <http://ex/g{i}> <http://www.opengis.net/ont/geosparql#asWKT> \"POINT({x} {y})\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> ."
        )
        .unwrap();
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    // Built as the server's warm-up builds it at start: an index build is the store's work,
    // not a query's.
    engine.spatial_index().unwrap();
    engine
}

fn tasks() -> BTreeSet<u64> {
    std::fs::read_dir("/proc/self/task")
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect()
}

fn answer(engine: &Engine, query: &str) -> String {
    let QueryResults::Solutions(mut s) = engine.query(&format!("{PREFIXES}{query}")).unwrap()
    else {
        panic!("not a SELECT")
    };
    let row = s.next().unwrap().unwrap();
    row.get("n").map_or("unbound".into(), ToString::to_string)
}

/// The threads that were not there before `run` and were seen while it ran (sampled), with
/// what `run` gave.
fn new_threads<T>(run: impl FnOnce() -> T) -> (usize, T) {
    let before = tasks();
    let done = Arc::new(AtomicBool::new(false));
    let sampler = {
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            let mut seen = BTreeSet::new();
            while !done.load(Ordering::Relaxed) {
                seen.extend(tasks());
                std::thread::yield_now();
            }
            seen
        })
    };
    // The sampler itself is new: wait until it is seen, so that it can be left out.
    let me = loop {
        let now = tasks();
        if let Some(t) = now.difference(&before).next() {
            break *t;
        }
    };
    let out = run();
    done.store(true, Ordering::Relaxed);
    let seen = sampler.join().unwrap();
    let new = seen.difference(&before).filter(|t| **t != me).count();
    (new, out)
}

#[test]
fn spatial_work_stays_on_the_query_pool() {
    if !std::path::Path::new("/proc/self/task").exists() {
        return; // Linux only
    }
    let engine = engine();
    // One thread: the query's own.
    par::set_query_threads(1);
    let (new, one) = new_threads(|| QUERIES.map(|q| answer(&engine, q)));
    assert_eq!(new, 0, "--query-threads 1 started {new} threads: {one:?}");
    // A pool of 3 threads, made by the first query; after that, 3 queries at once start none.
    par::set_query_threads(3);
    let warm = QUERIES.map(|q| answer(&engine, q));
    assert_eq!(warm, one, "the same answers on more threads");
    let (new, answers) = new_threads(|| {
        std::thread::scope(|scope| {
            let callers: Vec<_> = (0..3)
                .map(|_| scope.spawn(|| QUERIES.map(|q| answer(&engine, q))))
                .collect();
            callers
                .into_iter()
                .map(|c| c.join().unwrap())
                .collect::<Vec<_>>()
        })
    });
    assert!(answers.iter().all(|a| *a == one), "{answers:?}");
    // The 3 callers are new threads; nothing else is.
    assert!(
        new <= 3,
        "3 queries at once started {} threads of their own",
        new - 3
    );
}
