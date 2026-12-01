//! The spatial index saved beside each checkpoint (#491): a store opened again maps it rather
//! than building the index, with the same answers; a file saved for another checkpoint, other
//! indexed predicates or damaged is left alone and the index built as before.

use std::path::{Path, PathBuf};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::spatial::IndexedPredicates;
use tripletrail::store::Dataset;

const LAMBERT: &str = "http://www.opengis.net/def/crs/EPSG/0/31370";
const LOCAL: &str = "http://example.com/crs/site-grid";

/// Points and squares in CRS84, points in Lambert 72 (in the lon/lat frame), points in a CRS
/// with no transform (a tree of their own), an invalid and an empty geometry (not in a tree),
/// and points under a second predicate.
fn data() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..30 {
        for j in 0..30 {
            let (x, y) = (4.30 + f64::from(i) * 0.0103, 50.80 + f64::from(j) * 0.0061);
            let (d, e) = (x + 0.006, y + 0.004);
            let (lx, ly) = (145_000 + i * 710, 165_000 + j * 690);
            ttl += &format!(
                "ex:p{i}_{j} geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n\
                 ex:s{i}_{j} geo:hasGeometry [ geo:asWKT \"POLYGON(({x} {y}, {d} {y}, {d} {e}, {x} {e}, {x} {y}))\"^^geo:wktLiteral ] .\n\
                 ex:q{i}_{j} geo:hasGeometry [ geo:asWKT \"<{LAMBERT}> POINT({lx} {ly})\"^^geo:wktLiteral ] .\n\
                 ex:g{i}_{j} geo:hasGeometry [ geo:asWKT \"<{LOCAL}> POINT({i} {j})\"^^geo:wktLiteral ] .\n\
                 ex:c{i}_{j} ex:centre \"POINT({x} {y})\"^^geo:wktLiteral .\n"
            );
        }
    }
    ttl += "ex:bad geo:hasGeometry [ geo:asWKT \"POINT(1 2\"^^geo:wktLiteral ] .\n\
            ex:none geo:hasGeometry [ geo:asWKT \"POINT EMPTY\"^^geo:wktLiteral ] .\n";
    ttl
}

const QUERIES: [&str; 4] = [
    // A window over the lon/lat frame: CRS84 and Lambert 72 geometries.
    r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
       PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
       SELECT ?f WHERE { ?f geo:hasGeometry/geo:asWKT ?w .
         FILTER(geof:sfIntersects(?w, "POLYGON((4.33 50.82, 4.40 50.82, 4.40 50.88, 4.33 50.88, 4.33 50.82))"^^geo:wktLiteral)) }
       ORDER BY ?f"#,
    // A window in the CRS without a transform.
    r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
       PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
       SELECT ?f WHERE { ?f geo:hasGeometry/geo:asWKT ?w .
         FILTER(geof:sfWithin(?w, "<http://example.com/crs/site-grid> POLYGON((2.5 2.5, 9.5 2.5, 9.5 7.5, 2.5 7.5, 2.5 2.5))"^^geo:wktLiteral)) }
       ORDER BY ?f"#,
    // Nearest geometries.
    r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
       PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
       PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
       SELECT ?f WHERE { ?f geo:hasGeometry/geo:asWKT ?w .
         FILTER(geof:distance(?w, "POINT(4.35 50.85)"^^geo:wktLiteral, uom:metre) < 400) }
       ORDER BY ?f"#,
    // The second predicate, and the literals left out of the trees.
    r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
       PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
       SELECT ?f WHERE { { ?f <http://example.com/centre> ?w } UNION { ?f geo:hasGeometry/geo:asWKT ?w }
         FILTER(geof:sfIntersects(?w, "POLYGON((4.30 50.80, 4.32 50.80, 4.32 50.81, 4.30 50.81, 4.30 50.80))"^^geo:wktLiteral)
                || geof:isEmpty(?w)) }
       ORDER BY ?f"#,
];

fn answers(engine: &Engine) -> Vec<Vec<String>> {
    QUERIES
        .iter()
        .map(|q| match engine.query(q).unwrap() {
            QueryResults::Solutions(s) => s.map(|s| s.unwrap()[0].to_string()).collect(),
            _ => panic!("not a SELECT"),
        })
        .collect()
}

fn checkpoint(engine: &Engine) {
    let Dataset::TripleTrail(store) = engine.store() else {
        panic!("not the tripletrail store");
    };
    store.checkpoint().unwrap();
    engine.wait_for_saved_index();
}

/// The saved index files under `dir`.
fn saved(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        // A checkpoint's directory can go while this walks (the store retires the one before
        // in the background): what is gone holds no index file.
        let Ok(entries) = std::fs::read_dir(d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                n.starts_with("spatial-") && n.ends_with(".idx")
            }) {
                found.push(p);
            }
        }
    }
    found
}

/// A store loaded and checkpointed, and the answers of [`QUERIES`] on it, from a built index.
fn loaded(dir: &Path) -> Vec<Vec<String>> {
    let engine = Engine::open_tripletrail(dir).unwrap();
    engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    checkpoint(&engine);
    let expected = answers(&engine);
    assert!(!engine.spatial_index().unwrap().is_mapped());
    assert!(expected.iter().all(|a| !a.is_empty()), "{expected:?}");
    engine.wait_for_saved_index();
    expected
}

/// The modification time of the one saved index file under `dir`.
fn the_file(dir: &Path) -> (PathBuf, std::time::SystemTime) {
    let [file] = saved(dir).try_into().unwrap();
    let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
    (file, modified)
}

#[test]
fn a_checkpoint_after_writes_without_geometries_names_the_same_file() {
    let dir = tripletrail_testdir::tempdir("saved-index-unchanged");
    let expected = loaded(&dir);
    let before = the_file(&dir);
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(engine.spatial_index().unwrap().is_mapped());
    engine
        .update("INSERT DATA { <http://example.com/x> <http://example.com/p> 1 }")
        .unwrap();
    checkpoint(&engine);
    assert_eq!(the_file(&dir), before, "not written again");
    engine
        .update("INSERT DATA { <http://example.com/y> <http://example.com/p> 2 }")
        .unwrap();
    checkpoint(&engine);
    assert_eq!(the_file(&dir), before, "not written again");
    drop(engine);
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(engine.spatial_index().unwrap().is_mapped());
    assert_eq!(answers(&engine), expected);

    // A geometry written: a new file, and the old one goes.
    engine
        .update(
            r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
               INSERT DATA { <http://example.com/new> geo:hasGeometry [ geo:asWKT "POINT(4.351 50.851)"^^geo:wktLiteral ] }"#,
        )
        .unwrap();
    let after = answers(&engine);
    checkpoint(&engine);
    assert_ne!(the_file(&dir).0, before.0);
    drop(engine);
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(engine.spatial_index().unwrap().is_mapped());
    assert_eq!(answers(&engine), after);
}

#[test]
fn a_store_opened_again_maps_the_index_saved_with_its_checkpoint() {
    let dir = tripletrail_testdir::tempdir("saved-index");
    let expected = loaded(&dir);
    assert_eq!(
        saved(&dir).len(),
        1,
        "saved after the build on a clean store"
    );

    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(engine.spatial_index().unwrap().is_mapped());
    assert_eq!(answers(&engine), expected);

    // A write patches the mapped index (copying what it changes onto the heap); the next
    // checkpoint saves it again.
    engine
        .update(
            r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
               INSERT DATA { <http://example.com/new> geo:hasGeometry [ geo:asWKT "POINT(4.351 50.851)"^^geo:wktLiteral ] }"#,
        )
        .unwrap();
    let after = answers(&engine);
    assert!(
        after[2].contains(&"<http://example.com/new>".to_owned()),
        "{after:?}"
    );
    checkpoint(&engine);
    drop(engine);
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(engine.spatial_index().unwrap().is_mapped());
    assert_eq!(answers(&engine), after);
}

#[test]
fn a_checkpoint_saves_the_index_built_before_it() {
    let dir = tripletrail_testdir::tempdir("saved-index-checkpoint");
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    engine
        .update("INSERT DATA { <http://example.com/x> <http://example.com/p> 1 }")
        .unwrap();
    let expected = answers(&engine);
    assert!(
        saved(&dir).is_empty(),
        "the log holds a write: nothing to save it with"
    );
    checkpoint(&engine);
    assert_eq!(saved(&dir).len(), 1);
    drop(engine);
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(engine.spatial_index().unwrap().is_mapped());
    assert_eq!(answers(&engine), expected);
}

#[test]
fn a_saved_index_for_other_predicates_or_damaged_is_built_again() {
    let dir = tripletrail_testdir::tempdir("saved-index-stale");
    let expected = loaded(&dir);

    // Other indexed predicates: built, with the answers of the row-by-row evaluation.
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    engine.set_indexed_predicates(IndexedPredicates {
        except: ["http://example.com/centre".to_owned()].into(),
        ..IndexedPredicates::default()
    });
    assert!(!engine.spatial_index().unwrap().is_mapped());
    assert_eq!(answers(&engine), expected);
    drop(engine);

    // A damaged file: built, and the same answers.
    let [file] = saved(&dir).try_into().unwrap();
    let mut bytes = std::fs::read(&file).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x5a;
    std::fs::write(&file, &bytes).unwrap();
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(!engine.spatial_index().unwrap().is_mapped());
    assert_eq!(answers(&engine), expected);
    drop(engine);

    // Cut short: the same.
    std::fs::write(&file, &bytes[..bytes.len() / 3]).unwrap();
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(!engine.spatial_index().unwrap().is_mapped());
    assert_eq!(answers(&engine), expected);
}

#[test]
fn a_write_after_the_checkpoint_leaves_the_saved_index_unused() {
    let dir = tripletrail_testdir::tempdir("saved-index-written");
    loaded(&dir);
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    engine
        .update(
            r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
               INSERT DATA { <http://example.com/new> geo:hasGeometry [ geo:asWKT "POINT(4.351 50.851)"^^geo:wktLiteral ] }"#,
        )
        .unwrap();
    let expected = answers(&engine);
    drop(engine);
    // The write is in the log, not in the checkpoint the file was saved with.
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    assert!(!engine.spatial_index().unwrap().is_mapped());
    assert_eq!(answers(&engine), expected);
    assert!(expected[2].contains(&"<http://example.com/new>".to_owned()));
}
