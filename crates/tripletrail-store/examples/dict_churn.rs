//! Reproduction (#758): how the dictionary grows under churn. Loads `n` triples whose
//! objects are literals (strings, and WKT points every third), then runs `rounds` rounds that
//! each delete 10 % of them and insert as many with new literals, with a checkpoint after
//! each. Prints the sizes of `dict*.bin`, `dict*.idx`, `geoms*.bin` and the whole directory,
//! and the dead terms (`Store::dead_terms`), after the load and after every round. Then the
//! store is compacted (`Store::compact`, #759), and the same quads are loaded fresh into
//! `<dir>-fresh`, each with a row of its own.
//!
//! `cargo run --release -p tripletrail-store --example dict_churn <new dir> [n] [rounds]`
use oxigraph::model::{GraphName, Literal, NamedNode, Quad};
use std::path::Path;
use tripletrail_store::Store;

const WKT: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";

/// The triple of subject `i` in generation `g`: its literal changes with the generation.
fn triple(i: usize, g: usize) -> Quad {
    let s = NamedNode::new_unchecked(format!("http://example.org/s{i}"));
    let (p, o) = if i.is_multiple_of(3) {
        (
            "http://example.org/geometry",
            Literal::new_typed_literal(
                format!(
                    "POINT({:.6} {:.6})",
                    4.0 + (i % 1000) as f64 / 1000.0 + g as f64 * 1e-5,
                    50.0 + (i / 1000 % 1000) as f64 / 1000.0
                ),
                NamedNode::new_unchecked(WKT),
            ),
        )
    } else {
        (
            "http://example.org/value",
            Literal::new_simple_literal(format!("reading {i} of generation {g}")),
        )
    };
    Quad::new(s, NamedNode::new_unchecked(p), o, GraphName::DefaultGraph)
}

/// Bytes of the files of `dir` (and its checkpoint folders) whose names start with `prefix`
/// and end with `suffix`, or of every file with empty ones.
fn bytes(dir: &Path, prefix: &str, suffix: &str) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let meta = e.metadata().unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            if meta.is_dir() {
                // An old checkpoint on its way out is not the store's any more.
                if !name.starts_with("stale-") {
                    stack.push(e.path());
                }
            } else if name.starts_with(prefix) && name.ends_with(suffix) {
                total += meta.len();
            }
        }
    }
    total
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = Path::new(args.first().expect("a new store directory"));
    let number = |i: usize, default| args.get(i).map_or(default, |a| a.parse().unwrap());
    let (n, rounds): (usize, usize) = (number(1, 1_000_000), number(2, 10));
    let mut store = Store::open(dir).unwrap();
    store.bulk_load_quads((0..n).map(|i| triple(i, 0))).unwrap();
    store.checkpoint().unwrap();
    let mb = |b: u64| b as f64 / 1e6;
    println!(
        "| round | dict*.bin MB | dict*.idx MB | geoms*.bin MB | total MB | terms | dead | dead % | dead keys MB | dead geometries MB |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|");
    // On the store closed and opened again, as `tripletrail disk-usage` reads it: a store
    // knows the saved geometries of the checkpoint it opened from only.
    let report = |round: usize, store: Store| -> Store {
        drop(store);
        let store = Store::open(dir).unwrap();
        let dead = store.dead_terms(&|| false).unwrap();
        println!(
            "| {round} | {:.1} | {:.1} | {:.1} | {:.1} | {} | {} | {:.1} | {:.1} | {:.1} |",
            mb(bytes(dir, "dict", ".bin")),
            mb(bytes(dir, "dict", ".idx")),
            mb(bytes(dir, "geoms", ".bin")),
            mb(bytes(dir, "", "")),
            dead.terms,
            dead.dead,
            100.0 * dead.dead as f64 / dead.terms.max(1) as f64,
            mb(dead.key_bytes),
            mb(dead.geometry_bytes),
        );
        store
    };
    store = report(0, store);
    // Generation of each subject's current triple.
    let mut generation = vec![0usize; n];
    for round in 1..=rounds {
        // A tenth of the subjects, a different tenth each round (all of them every 10 rounds).
        let chosen: Vec<usize> = (0..n).filter(|i| i % 10 == (round - 1) % 10).collect();
        for batch in chosen.chunks(100_000) {
            store
                .transaction(|txn| {
                    for &i in batch {
                        txn.remove(triple(i, generation[i]).as_ref());
                        txn.insert(triple(i, round).as_ref());
                    }
                    Ok::<_, tripletrail_store::StoreError>(())
                })
                .unwrap();
        }
        for &i in &chosen {
            generation[i] = round;
        }
        store.checkpoint().unwrap();
        store = report(round, store);
    }
    let quads: Vec<Quad> = store.iter().collect();
    drop(store);
    let started = std::time::Instant::now();
    let done = Store::compact(dir, &mut |_| {}).unwrap();
    eprintln!(
        "compacted in {:.1} s: {} of {} terms dropped",
        started.elapsed().as_secs_f64(),
        done.dropped(),
        done.terms_before
    );
    let mb_row = |label: &str, dir: &Path| {
        let store = Store::open(dir).unwrap();
        let dead = store.dead_terms(&|| false).unwrap();
        println!(
            "| {label} | {:.1} | {:.1} | {:.1} | {:.1} | {} | {} | {:.1} | {:.1} | {:.1} |",
            mb(bytes(dir, "dict", ".bin")),
            mb(bytes(dir, "dict", ".idx")),
            mb(bytes(dir, "geoms", ".bin")),
            mb(bytes(dir, "", "")),
            dead.terms,
            dead.dead,
            100.0 * dead.dead as f64 / dead.terms.max(1) as f64,
            mb(dead.key_bytes),
            mb(dead.geometry_bytes),
        );
    };
    mb_row("compacted", dir);
    let fresh_dir = dir.with_file_name(format!(
        "{}-fresh",
        dir.file_name().unwrap().to_string_lossy()
    ));
    {
        let fresh = Store::open(&fresh_dir).unwrap();
        fresh.bulk_load_quads(quads).unwrap();
        fresh.checkpoint().unwrap();
    }
    mb_row("fresh load", &fresh_dir);
}
