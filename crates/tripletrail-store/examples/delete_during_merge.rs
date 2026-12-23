//! Microbenchmark: adds a graph to a large store on disk in small commits and deletes it
//! again the same way, so that its deletes undo changes a merge in the background is folding
//! in (#1576): the longest commits, which the store's slow-commit log line explains.
//!
//! `taskset -c 0 cargo run --release -p tripletrail-store --example delete_during_merge [store quads] [graph quads] [quads per commit] [rounds] [dir]`
//! The store needs more than 16.8 million quads: smaller ones have no runs to merge.
use oxigraph::model::{GraphName, Literal, NamedNode, Quad};
use std::time::Instant;
use tripletrail_store::{Store, StoreError};

fn quad(i: usize, graph: &str) -> Quad {
    Quad::new(
        NamedNode::new_unchecked(format!("http://example.org/{graph}/s{}", i / 8)),
        NamedNode::new_unchecked(format!("http://example.org/p{}", i % 8)),
        Literal::new_simple_literal(format!("value {}", i.wrapping_mul(7_919) % 5_000_000)),
        GraphName::NamedNode(NamedNode::new_unchecked(format!(
            "http://example.org/{graph}"
        ))),
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize, default| args.get(i).map_or(default, |a| a.parse().unwrap());
    let (total, graph, each) = (number(0, 18_000_000), number(1, 500_000), number(2, 2_000));
    let rounds = number(3, 3);
    let store = match args.get(4) {
        Some(dir) => Store::open(dir).unwrap(),
        None => Store::new(),
    };
    let t = Instant::now();
    store
        .bulk_load_quads((0..total).map(|i| quad(i, "base")))
        .unwrap();
    println!("loaded {total} quads in {:.1} s", t.elapsed().as_secs_f64());
    for round in 0..rounds {
        let name = format!("graph{round}");
        for delete in [false, true] {
            let mut ms = Vec::new();
            for from in (0..graph).step_by(each) {
                let quads: Vec<Quad> = (from..(from + each).min(graph))
                    .map(|i| quad(i, &name))
                    .collect();
                let t = Instant::now();
                store
                    .transaction(|txn| {
                        for q in &quads {
                            if delete {
                                txn.remove(q);
                            } else {
                                txn.insert(q);
                            }
                        }
                        Ok::<_, StoreError>(())
                    })
                    .unwrap();
                ms.push(t.elapsed().as_secs_f64() * 1e3);
            }
            ms.sort_by(f64::total_cmp);
            println!(
                "round {round} {}: {} commits, median {:.1} ms, longest {:.0} ms, all {:.1} s",
                if delete { "delete" } else { "add" },
                ms.len(),
                ms[ms.len() / 2],
                ms[ms.len() - 1],
                ms.iter().sum::<f64>() / 1e3,
            );
        }
    }
    let t = Instant::now();
    store.wait_for_merges();
    println!("merges ended after {:.1} s", t.elapsed().as_secs_f64());
    assert_eq!(store.len(), total);
}
