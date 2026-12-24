//! An online compaction gives every term a new id, so its cutover waits for whatever reads old
//! ids in the store (`Store::reading`): also for a build of the spatial index, and for a write,
//! which brings what the engine derived from the data up to date after its commit (#1611).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{GraphName, Literal, NamedNode, Quad};
use tripletrail_store::{OnlineCompaction, OnlineOutcome};

/// An engine on a store in `dir` that holds this many points.
fn with_points(dir: &Path, points: i32) -> Engine {
    let engine = Engine::open_tripletrail(dir).unwrap();
    let mut data = String::from("@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n");
    for i in 0..points {
        data += &format!(
            "<urn:s{i}> geo:asWKT \"POINT({} {})\"^^geo:wktLiteral .\n",
            4.0 + f64::from(i % 200) * 0.001,
            50.0 + f64::from(i / 200) * 0.001
        );
    }
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    engine
}

/// Leaves a term no quad uses: without one there is nothing to compact.
fn leave_a_dead_term(engine: &Engine) {
    for verb in ["INSERT", "DELETE"] {
        engine
            .update(&format!("{verb} DATA {{ <urn:x> <urn:dead> \"dead\" }}"))
            .unwrap();
    }
}

/// Whether a compaction finds `work` running: `work` is done over and over on another thread,
/// and compactions that wait for no read are tried until one gives up because of it.
fn held_up_by(name: &str, points: i32, work: impl Fn(&Engine) + Sync) -> bool {
    let dir = tripletrail_testdir::tempdir(&format!("compaction-readings-{name}"));
    let engine = with_points(&dir, points);
    let options = OnlineCompaction {
        drain: Duration::ZERO,
        ..OnlineCompaction::default()
    };
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                work(&engine);
            }
        });
        let start = Instant::now();
        let mut held_up = false;
        while !held_up && start.elapsed() < Duration::from_secs(20) {
            leave_a_dead_term(&engine);
            let outcome = engine.compact(&options, &mut |_| {});
            held_up = matches!(outcome, Ok(OnlineOutcome::GaveUp(why)) if why.contains("reads still ran"));
        }
        done.store(true, Ordering::SeqCst);
        held_up
    })
}

#[test]
fn a_compaction_waits_for_an_index_build() {
    assert!(held_up_by("build", 20_000, |engine| {
        engine.invalidate();
        engine.spatial_index().unwrap();
    }));
}

/// As a follower applies its leader's transactions.
#[test]
fn a_compaction_waits_for_a_write() {
    let quads: Vec<Quad> = (0..2_000)
        .map(|i| {
            Quad::new(
                NamedNode::new_unchecked(format!("urn:s{i}")),
                NamedNode::new_unchecked("urn:n"),
                Literal::from(i),
                GraphName::DefaultGraph,
            )
        })
        .collect();
    let insert = AtomicBool::new(false);
    assert!(held_up_by("write", 200, |engine| {
        let insert = !insert.fetch_xor(true, Ordering::SeqCst);
        engine
            .apply_logged(
                &quads
                    .iter()
                    .map(|q| (insert, q.clone()))
                    .collect::<Vec<_>>(),
            )
            .unwrap();
    }));
}

/// Writes that go on, more than one at a time, don't keep a compaction from its cutover.
#[test]
fn a_compaction_finishes_under_steady_writes() {
    let dir = tripletrail_testdir::tempdir("compaction-readings-steady");
    let engine = with_points(&dir, 2_000);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for thread in 0..3 {
            let (engine, done) = (&engine, &done);
            scope.spawn(move || {
                let mut i = 0;
                while !done.load(Ordering::SeqCst) {
                    i += 1;
                    let quad = Quad::new(
                        NamedNode::new_unchecked(format!("urn:t{thread}")),
                        NamedNode::new_unchecked("urn:n"),
                        Literal::from(i),
                        GraphName::DefaultGraph,
                    );
                    if thread < 2 {
                        engine.update(&format!("INSERT DATA {{ {quad} }}")).unwrap();
                    } else {
                        engine.apply_logged(&[(true, quad)]).unwrap();
                    }
                }
            });
        }
        for _ in 0..5 {
            leave_a_dead_term(&engine);
            let outcome = engine.compact(&OnlineCompaction::default(), &mut |_| {});
            assert!(
                matches!(outcome, Ok(OnlineOutcome::Compacted(_))),
                "{outcome:?}"
            );
        }
        done.store(true, Ordering::SeqCst);
    });
}
