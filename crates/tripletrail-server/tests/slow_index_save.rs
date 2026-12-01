//! A dataset deleted, and a server stopped, while the spatial index of a dataset is still
//! being saved beside its checkpoint (#707): both answer as without the save, and leave the
//! saved index whole or gone, never half written. In a test binary of its own: the slowed
//! save is process-wide.

use std::path::Path;
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::store::Dataset;
use tripletrail_server::{Options, Server};

const TOKEN: &str = "slow-save";
const WINDOW: &str = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
SELECT (COUNT(*) AS ?n) WHERE { ?f geo:hasGeometry/geo:asWKT ?w
  FILTER(geof:sfIntersects(?w, \"POLYGON((4.3 50.8, 4.4 50.8, 4.4 50.9, 4.3 50.9, 4.3 50.8))\"^^geo:wktLiteral)) }";

/// A dataset of points at `dir`, loaded and checkpointed, without a saved index.
fn prepared(dir: &Path) {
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
    let engine = Engine::open_tripletrail(dir).unwrap();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let Dataset::TripleTrail(store) = engine.store() else {
        panic!("not the tripletrail store");
    };
    store.checkpoint().unwrap();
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

fn admin(method: &str, url: &str) -> ureq::Request {
    ureq::request(method, url).set("Authorization", &format!("Bearer {TOKEN}"))
}

/// Attaches the dataset at `dir` as `name`, and asks it a spatial query: its index is built,
/// then saved beside its checkpoint, slowly.
fn attached_and_queried(base: &str, name: &str, dir: &Path) {
    let r = admin("POST", &format!("{base}/$/datasets"))
        .query("name", name)
        .query("location", &dir.to_string_lossy())
        .call()
        .unwrap();
    assert_eq!(r.status(), 200);
    let r = ureq::get(&format!("{base}/{name}/query"))
        .query("query", WINDOW)
        .call()
        .unwrap();
    assert!(r.into_string().unwrap().contains("187"));
}

#[test]
fn a_delete_and_a_stop_during_a_slow_index_save_answer_as_before() {
    tripletrail::slow_spatial_index_saves(1_500);
    let dir = tripletrail_testdir::tempdir("slow-index-save");
    let (gone, kept) = (dir.join("gone"), dir.join("kept"));
    prepared(&gone);
    prepared(&kept);
    let server = Server::bind(
        "127.0.0.1:0",
        Vec::new(),
        Options {
            threads: 4,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("server")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    let running = std::thread::spawn(move || server.run_until_stopped());

    // Deleted with its files while its index is saved: not a 500, and nothing left.
    attached_and_queried(&base, "gone", &gone);
    let started = Instant::now();
    let r = admin("DELETE", &format!("{base}/$/datasets/gone"))
        .query("delete-files", "true")
        .call()
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(started.elapsed() >= Duration::from_millis(500));
    assert!(!gone.exists());

    // Stopped while its index is saved: the saved index is whole.
    attached_and_queried(&base, "kept", &kept);
    handle.stop();
    running.join().unwrap();
    // The handle holds the server's datasets: the last of their engines goes with it.
    drop(handle);
    let names = files(&kept);
    assert!(names.iter().any(|n| n == "spatial.key"), "{names:?}");
    assert!(!names.iter().any(|n| n.ends_with(".tmp")), "{names:?}");
    tripletrail::slow_spatial_index_saves(0);
    let engine = Engine::open_tripletrail(&kept).unwrap();
    assert!(engine.spatial_index().unwrap().is_mapped());
}
