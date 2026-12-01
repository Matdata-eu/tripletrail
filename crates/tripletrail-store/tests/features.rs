//! The feature table (#678): saved with each checkpoint as `features.bin`, patched from the
//! write-ahead log and from commits, built again when it is missing, stale or damaged, and
//! always answering as the quad indexes do.

use oxigraph::io::RdfFormat;
use oxigraph::model::{GraphNameRef, Literal, NamedNodeRef, Quad, QuadRef};
use std::path::{Path, PathBuf};
use tripletrail_store::{FeatureRow, GraphSelector, Store, TermId};

const GEO: &str = "http://www.opengis.net/ont/geosparql#";

const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:brussels a ex:Station ; geo:hasGeometry ex:g1 .
ex:g1 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)"^^geo:wktLiteral .
ex:ghent a ex:Station ; geo:hasDefaultGeometry ex:g2 ; geo:hasGeometry ex:g3 .
ex:g2 geo:asWKT "POINT(3.71 51.04)"^^geo:wktLiteral .
ex:g3 geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/32631> LINESTRING(550000 5650000, 551000 5651000)"^^geo:wktLiteral .
ex:nowhere a ex:Station .
ex:broken a ex:Station ; geo:hasGeometry ex:g4 .
ex:g4 geo:asWKT "POINT(1"^^geo:wktLiteral .
ex:mars a ex:Station ; geo:hasGeometry ex:g5 .
ex:g5 geo:asWKT "<http://example.com/crs/mars> POINT(1 2)"^^geo:wktLiteral .
ex:line a ex:Track ; geo:hasGeometry ex:g6 .
ex:g6 geo:asWKT "LINESTRING(4 50, 5 51)"^^geo:wktLiteral .
GRAPH ex:other {
    ex:antwerp a ex:Station ; geo:hasGeometry ex:g7 .
    ex:g7 geo:asWKT "POINT(4.42 51.22)"^^geo:wktLiteral .
}
"#;

fn ex(s: &str) -> NamedNodeRef<'_> {
    NamedNodeRef::new_unchecked(s)
}

fn id(store: &Store, iri: &str) -> TermId {
    store.term_id(ex(iri).into()).unwrap()
}

fn station(store: &Store) -> TermId {
    id(store, "http://example.com/Station")
}

/// The rows of the stations, checked against the quad indexes.
fn stations(store: &Store, graph: GraphSelector) -> Vec<FeatureRow> {
    let snapshot = store.snapshot();
    let rows = snapshot.class_features(station(store), graph);
    assert_eq!(
        rows,
        snapshot.class_features_by_lookup(station(store), graph),
        "the table answers as the quad indexes"
    );
    rows
}

fn names(store: &Store, rows: &[FeatureRow]) -> Vec<String> {
    let snapshot = store.snapshot();
    rows.iter()
        .map(|r| {
            let f = snapshot.term(r.feature).unwrap().to_string();
            f.trim_start_matches("<http://example.com/")
                .trim_end_matches('>')
                .to_owned()
        })
        .collect()
}

fn load(store: &Store) {
    store
        .bulk_load(RdfFormat::TriG, DATA.as_bytes())
        .expect("loads");
}

fn checkpoint_dir(dir: &Path) -> PathBuf {
    let n = std::fs::read_to_string(dir.join("CURRENT")).unwrap();
    dir.join(format!("checkpoint-{}", n.trim()))
}

fn table_file(dir: &Path) -> PathBuf {
    checkpoint_dir(dir).join("features.bin")
}

#[test]
fn the_table_holds_each_feature_and_literal_once() {
    let store = Store::new();
    load(&store);
    let rows = stations(&store, GraphSelector::Default);
    let mut got = names(&store, &rows);
    got.sort();
    // The broken literal has no row; `nowhere` has no geometry; `antwerp` is in another graph.
    assert_eq!(got, ["brussels", "ghent", "ghent", "mars"]);
    let of = |name: &str| {
        rows.iter()
            .zip(names(&store, &rows))
            .filter(|(_, n)| n == name)
            .map(|(r, _)| *r)
            .collect::<Vec<_>>()
    };
    // Belgian Lambert 72, tag 4: its frame box is in lon/lat around Brussels.
    let brussels = of("brussels")[0];
    assert_eq!(brussels.crs_tag, 4);
    let b = brussels.frame.unwrap();
    assert!(
        b[0] > 4.3 && b[2] < 4.4 && b[1] > 50.8 && b[3] < 50.9,
        "{b:?}"
    );
    // A CRS84 point: its own box; WGS 84 / UTM 31N (tag 4 + 16): transformed.
    let ghent = of("ghent");
    assert_eq!(ghent.len(), 2);
    assert!(
        ghent
            .iter()
            .any(|r| r.crs_tag == 0 && r.frame.unwrap()[0] <= 3.71 && r.frame.unwrap()[2] >= 3.71)
    );
    assert!(ghent.iter().any(|r| r.crs_tag == 20 && r.frame.is_some()));
    // A CRS without a transform: a row, without a frame box, tag 2 (named by its IRI).
    let mars = of("mars")[0];
    assert_eq!((mars.frame, mars.crs_tag), (None, 2));
    // Of every graph, the antwerp station too; its geometry is in the same graph.
    let all = names(&store, &stations(&store, GraphSelector::All));
    assert!(all.contains(&"antwerp".to_owned()));
    // The other class has its own rows from the same table.
    let snapshot = store.snapshot();
    let track = id(&store, "http://example.com/Track");
    assert_eq!(
        snapshot.class_features(track, GraphSelector::Default).len(),
        1
    );
    assert!(
        snapshot
            .class_features(
                id(&store, "http://example.com/brussels"),
                GraphSelector::All
            )
            .is_empty()
    );
}

/// Writes that touch the table: a new feature, a link removed, a literal changed.
fn change(store: &Store) {
    let geo = |s: &str| oxigraph::model::NamedNode::new_unchecked(format!("{GEO}{s}"));
    let wkt = |s: &str| Literal::new_typed_literal(s, geo("wktLiteral"));
    let quad = |s: &str, p: oxigraph::model::NamedNode, o: oxigraph::model::Term| {
        Quad::new(ex(s).into_owned(), p, o, GraphNameRef::DefaultGraph)
    };
    let a = oxigraph::model::vocab::rdf::TYPE.into_owned();
    store
        .insert(&quad(
            "http://example.com/liege",
            a,
            ex("http://example.com/Station").into_owned().into(),
        ))
        .unwrap();
    store
        .insert(&quad(
            "http://example.com/liege",
            geo("hasGeometry"),
            ex("http://example.com/g8").into_owned().into(),
        ))
        .unwrap();
    store
        .insert(&quad(
            "http://example.com/g8",
            geo("asWKT"),
            wkt("POINT(5.57 50.62)").into(),
        ))
        .unwrap();
    store
        .remove(QuadRef::from(&quad(
            "http://example.com/ghent",
            geo("hasDefaultGeometry"),
            ex("http://example.com/g2").into_owned().into(),
        )))
        .unwrap();
    store
        .remove(QuadRef::from(&quad(
            "http://example.com/g1",
            geo("asWKT"),
            wkt("<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)").into(),
        )))
        .unwrap();
    store
        .insert(&quad(
            "http://example.com/g1",
            geo("asWKT"),
            wkt("POINT(4.36 50.84)").into(),
        ))
        .unwrap();
}

fn assert_changed(store: &Store) {
    let rows = stations(store, GraphSelector::Default);
    let mut got = names(store, &rows);
    got.sort();
    assert_eq!(got, ["brussels", "ghent", "liege", "mars"]);
    let brussels = rows
        .iter()
        .zip(names(store, &rows))
        .find(|(_, n)| n == "brussels")
        .unwrap()
        .0;
    assert_eq!(brussels.crs_tag, 0);
}

#[test]
fn the_table_is_saved_with_each_checkpoint_and_patched_from_the_log() {
    let dir = tripletrail_testdir::tempdir("features-saved");
    {
        let store = Store::open(&dir).unwrap();
        load(&store);
    }
    // Written with the checkpoint of the load, and summed.
    assert!(table_file(&dir).exists());
    let sums = std::fs::read_to_string(checkpoint_dir(&dir).join("checksums")).unwrap();
    assert!(sums.lines().any(|l| l.starts_with("features.bin ")));
    {
        let store = Store::open(&dir).unwrap();
        assert_eq!(stations(&store, GraphSelector::Default).len(), 4);
        assert_eq!(store.features_built(), 0, "read from the checkpoint");
        // Commits after the store opened patch it.
        change(&store);
        assert_changed(&store);
        assert_eq!(store.features_built(), 0, "patched, not built");
    }
    {
        // The log replayed on the saved table.
        let store = Store::open(&dir).unwrap();
        assert_changed(&store);
        assert_eq!(store.features_built(), 0, "patched from the log");
        store.checkpoint().unwrap();
        assert_changed(&store);
    }
    for read_only in [false, true] {
        let store = if read_only {
            Store::open_read_only(&dir)
        } else {
            Store::open(&dir)
        }
        .unwrap();
        assert_changed(&store);
        assert_eq!(store.features_built(), 0, "saved by the checkpoint");
    }
    // Read-only, with a log to replay.
    {
        let store = Store::open(&dir).unwrap();
        store
            .remove(QuadRef::new(
                ex("http://example.com/mars"),
                oxigraph::model::vocab::rdf::TYPE,
                ex("http://example.com/Station"),
                GraphNameRef::DefaultGraph,
            ))
            .unwrap();
        store
            .remove(QuadRef::new(
                ex("http://example.com/liege"),
                NamedNodeRef::new_unchecked(&format!("{GEO}hasGeometry")),
                ex("http://example.com/g8"),
                GraphNameRef::DefaultGraph,
            ))
            .unwrap();
    }
    let store = Store::open_read_only(&dir).unwrap();
    let mut got = names(&store, &stations(&store, GraphSelector::Default));
    got.sort();
    assert_eq!(got, ["brussels", "ghent"]);
    assert_eq!(store.features_built(), 0);
}

#[test]
fn a_missing_stale_or_damaged_table_is_built_again() {
    type Damage = fn(&Path);
    let damages: [(&str, Damage); 5] = [
        ("missing", |p| std::fs::remove_file(p).unwrap()),
        ("damaged", |p| {
            let mut b = std::fs::read(p).unwrap();
            let last = b.len() - 1;
            b[last] ^= 0x55;
            std::fs::write(p, b).unwrap();
        }),
        ("another-stamp", |p| {
            let mut b = std::fs::read(p).unwrap();
            b[8] ^= 1;
            std::fs::write(p, b).unwrap();
        }),
        ("newer", |p| {
            let mut b = std::fs::read(p).unwrap();
            b[7] = b'9';
            std::fs::write(p, b).unwrap();
        }),
        ("short", |p| {
            let b = std::fs::read(p).unwrap();
            std::fs::write(p, &b[..b.len() - 8]).unwrap();
        }),
    ];
    for (name, damage) in damages {
        let dir = tripletrail_testdir::tempdir(&format!("features-{name}"));
        {
            let store = Store::open(&dir).unwrap();
            load(&store);
        }
        damage(&table_file(&dir));
        {
            let store = Store::open(&dir).unwrap();
            store.wait_verified().unwrap();
            assert_eq!(stations(&store, GraphSelector::Default).len(), 4, "{name}");
            assert_eq!(store.features_built(), 1, "{name}");
            // The writes after it patch the table built.
            change(&store);
            assert_changed(&store);
            assert_eq!(store.features_built(), 1, "{name}");
            store.checkpoint().unwrap();
        }
        // The next checkpoint wrote it again.
        let store = Store::open(&dir).unwrap();
        assert_changed(&store);
        assert_eq!(store.features_built(), 0, "{name}");
    }
}

#[test]
fn a_view_that_hides_rows_or_holds_a_transaction_reads_the_quads() {
    let store = Store::new();
    load(&store);
    let class = station(&store);
    store
        .transaction(|t| {
            t.remove(QuadRef::new(
                ex("http://example.com/ghent"),
                NamedNodeRef::new_unchecked(&format!("{GEO}hasGeometry")),
                ex("http://example.com/g3"),
                GraphNameRef::DefaultGraph,
            ));
            let view = t.view();
            assert_eq!(view.class_features(class, GraphSelector::Default).len(), 3);
            Ok::<_, tripletrail_store::StoreError>(())
        })
        .unwrap();
    assert_eq!(stations(&store, GraphSelector::Default).len(), 3);
}

#[test]
fn commits_that_touch_no_geometry_keep_the_table_current() {
    let dir = tripletrail_testdir::tempdir("features-unrelated");
    let store = Store::open(&dir).unwrap();
    load(&store);
    assert_eq!(stations(&store, GraphSelector::Default).len(), 4);
    let built = store.features_built();
    let unrelated = |i: usize| {
        Quad::new(
            ex("http://example.com/s"),
            ex("http://example.com/p"),
            Literal::from(i as i64),
            GraphNameRef::DefaultGraph,
        )
    };
    // More small commits than the store keeps a record of.
    for i in 0..70 {
        store.insert(&unrelated(i)).unwrap();
    }
    store.checkpoint().unwrap();
    assert_eq!(store.features_built(), built, "after 70 commits");
    // One commit too large to keep a record of, with and without a new feature.
    store
        .extend((100..70_100).map(unrelated).collect::<Vec<_>>())
        .unwrap();
    store.checkpoint().unwrap();
    assert_eq!(store.features_built(), built, "after 70,000 quads");
    let mut quads: Vec<Quad> = (100_000..170_000).map(unrelated).collect();
    let geo = |s: &str| oxigraph::model::NamedNode::new_unchecked(format!("{GEO}{s}"));
    quads.push(Quad::new(
        ex("http://example.com/namur"),
        oxigraph::model::vocab::rdf::TYPE,
        ex("http://example.com/Station"),
        GraphNameRef::DefaultGraph,
    ));
    quads.push(Quad::new(
        ex("http://example.com/namur"),
        geo("hasGeometry"),
        ex("http://example.com/g9"),
        GraphNameRef::DefaultGraph,
    ));
    quads.push(Quad::new(
        ex("http://example.com/g9"),
        geo("asWKT"),
        Literal::new_typed_literal("POINT(4.86 50.47)", geo("wktLiteral")),
        GraphNameRef::DefaultGraph,
    ));
    store.extend(quads).unwrap();
    store.checkpoint().unwrap();
    assert_eq!(
        store.features_built(),
        built,
        "after a large commit with a feature"
    );
    assert_eq!(stations(&store, GraphSelector::Default).len(), 5);
    drop(store);
    let store = Store::open(&dir).unwrap();
    assert_eq!(stations(&store, GraphSelector::Default).len(), 5);
    assert_eq!(store.features_built(), 0);
}
