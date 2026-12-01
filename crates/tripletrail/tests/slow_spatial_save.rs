//! A spatial index save that is still running when the engine goes (#707): the last clone of
//! the engine waits for it before the store's lock is released, so the store opened again
//! finds the file whole. In a test binary of its own: the slowed save is process-wide.

use std::path::Path;
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::store::Dataset;

fn data() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..40 {
        for j in 0..40 {
            let (x, y) = (4.30 + f64::from(i) * 0.01, 50.80 + f64::from(j) * 0.006);
            ttl += &format!(
                "ex:p{i}_{j} geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n"
            );
        }
    }
    ttl
}

/// The names of the files under `dir`, at any depth.
fn files(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else {
                found.push(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    found
}

#[test]
fn a_dropped_engine_waits_for_a_slow_index_save() {
    tripletrail::slow_spatial_index_saves(1_500);
    let dir = tripletrail_testdir::tempdir("slow-spatial-save");
    {
        let engine = Engine::open_tripletrail(&*dir).unwrap();
        engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
        let Dataset::TripleTrail(store) = engine.store() else {
            panic!("not the tripletrail store");
        };
        store.checkpoint().unwrap();
    }
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    // Built from the clean checkpoint, and saved beside it on a thread of its own, slowly.
    assert!(!engine.spatial_index().unwrap().is_mapped());
    let clone = engine.clone();
    let started = Instant::now();
    drop(engine);
    // Another clone still holds the engine: nothing waits yet.
    assert!(started.elapsed() < Duration::from_secs(1));
    drop(clone);
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(1_000), "{waited:?}");
    let names = files(&dir);
    assert!(names.iter().any(|n| n == "spatial.key"), "{names:?}");
    assert!(!names.iter().any(|n| n.ends_with(".tmp")), "{names:?}");
    // Opened again at once: the saved index is whole, and mapped instead of built.
    tripletrail::slow_spatial_index_saves(0);
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(engine.spatial_index().unwrap().is_mapped());
}
