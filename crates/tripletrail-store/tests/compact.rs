//! `Store::compact` (#759, DR 0013 §1 and §4): a closed store rewritten with only the terms
//! its quads use. After churn it is about the size of a fresh load of the same quads, its
//! answers are the same, and a kill in the middle leaves the store as it was.

use oxigraph::model::{
    BlankNode, GraphName, Literal, NamedNode, NamedOrBlankNode, Quad, Term, Triple,
};
use std::collections::BTreeSet;
use std::path::Path;
use tripletrail_store::{Store, StoreError};

const WKT: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";

/// The quad of subject `i` in generation `g`: its object changes with the generation. Every
/// third object is a WKT point; the others are strings, language strings, typed literals,
/// blank nodes and triple terms, in named graphs too.
fn quad(i: usize, g: usize) -> Quad {
    let s = NamedNode::new_unchecked(format!("http://example.org/s{i}"));
    let (p, o): (&str, Term) = match i % 6 {
        0 | 3 => (
            "geometry",
            Literal::new_typed_literal(
                format!(
                    "POINT({:.6} {:.6})",
                    4.0 + (i % 1000) as f64 / 1000.0 + g as f64 * 1e-5,
                    50.0 + (i / 1000 % 1000) as f64 / 1000.0
                ),
                NamedNode::new_unchecked(WKT),
            )
            .into(),
        ),
        1 => (
            "label",
            Literal::new_language_tagged_literal_unchecked(format!("station {i} v{g}"), "nl")
                .into(),
        ),
        2 => (
            "note",
            Literal::new_typed_literal(
                format!("code-{i}-{g}"),
                NamedNode::new_unchecked("http://example.org/Code"),
            )
            .into(),
        ),
        4 => ("node", BlankNode::new_unchecked(format!("b{i}g{g}")).into()),
        _ => (
            "said",
            Triple::new(
                NamedNode::new_unchecked(format!("http://example.org/a{i}")),
                NamedNode::new_unchecked("http://example.org/p"),
                Literal::new_simple_literal(format!("value {g}")),
            )
            .into(),
        ),
    };
    let graph = if i.is_multiple_of(5) {
        GraphName::NamedNode(NamedNode::new_unchecked(format!(
            "http://example.org/g{}",
            g % 3
        )))
    } else {
        GraphName::DefaultGraph
    };
    Quad::new(
        NamedOrBlankNode::NamedNode(s),
        NamedNode::new_unchecked(format!("http://example.org/{p}")),
        o,
        graph,
    )
}

/// Bytes of the current checkpoint's files whose names start with `prefix` and end with
/// `suffix`.
fn bytes(dir: &Path, prefix: &str, suffix: &str) -> u64 {
    let n = std::fs::read_to_string(dir.join("CURRENT")).unwrap();
    let checkpoint = dir.join(format!("checkpoint-{}", n.trim()));
    std::fs::read_dir(checkpoint)
        .unwrap()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with(prefix) && name.ends_with(suffix)
        })
        .map(|e| e.metadata().unwrap().len())
        .sum()
}

fn terms_bytes(dir: &Path) -> u64 {
    bytes(dir, "dict", ".bin") + bytes(dir, "geoms", ".bin")
}

fn answers(store: &Store) -> BTreeSet<String> {
    store.iter().map(|q| q.to_string()).collect()
}

/// A store of `n` subjects after `rounds` rounds that each replace a tenth of them, with a
/// checkpoint after each; the subjects' current generations.
fn churned(dir: &Path, n: usize, rounds: usize) -> Vec<usize> {
    let store = Store::open(dir).unwrap();
    store.bulk_load_quads((0..n).map(|i| quad(i, 0))).unwrap();
    store.checkpoint().unwrap();
    let mut generation = vec![0usize; n];
    for round in 1..=rounds {
        let chosen: Vec<usize> = (0..n).filter(|i| i % 10 == (round - 1) % 10).collect();
        store
            .transaction(|txn| {
                for &i in &chosen {
                    txn.remove(quad(i, generation[i]).as_ref());
                    txn.insert(quad(i, round).as_ref());
                }
                Ok::<_, StoreError>(())
            })
            .unwrap();
        for &i in &chosen {
            generation[i] = round;
        }
        store.checkpoint().unwrap();
    }
    generation
}

#[test]
fn compaction_gives_back_the_space_of_dead_terms() {
    let n = 20_000;
    let dir = tripletrail_testdir::tempdir("compact-churn");
    let generation = churned(&dir, n, 10);
    // A last transaction stays in the log: compaction folds it in.
    {
        let store = Store::open(&dir).unwrap();
        store
            .transaction(|txn| {
                txn.insert(quad(n, 99).as_ref());
                Ok::<_, StoreError>(())
            })
            .unwrap();
    }
    let (before, grown, dead) = {
        let store = Store::open(&dir).unwrap();
        let dead = store.dead_terms(&|| false).unwrap();
        (answers(&store), terms_bytes(&dir), dead)
    };
    assert!(dead.dead > 0, "{dead:?}");

    let mut lines = Vec::new();
    let report = Store::compact(&dir, &mut |l| lines.push(l.to_owned())).unwrap();
    assert_eq!(report.terms_before, dead.terms, "{report:?}");
    assert_eq!(report.dropped(), dead.dead, "{report:?}");
    assert_eq!(report.quads as usize, before.len(), "{report:?}");
    assert!(report.bytes_after < report.bytes_before, "{report:?}");
    assert!(!lines.is_empty());

    // The same answers, from the new checkpoint, with no dead terms left.
    let store = Store::open(&dir).unwrap();
    assert_eq!(answers(&store), before);
    assert_eq!(store.dead_terms(&|| false).unwrap().dead, 0);
    // Geometries are read from the saved ones of the new checkpoint.
    for i in (0..n)
        .step_by(3)
        .filter(|i| i % 6 == 0 || i % 6 == 3)
        .take(50)
    {
        let q = quad(i, generation[i]);
        let g = store.geometry(q.object.as_ref()).unwrap();
        assert!(
            format!("{:?}", g.geometry).starts_with("POINT(4."),
            "{q} {:?}",
            g.geometry
        );
    }
    // The store takes writes, and a term dropped can come back.
    store
        .transaction(|txn| {
            txn.insert(quad(1, 0).as_ref());
            txn.remove(quad(n, 99).as_ref());
            Ok::<_, StoreError>(())
        })
        .unwrap();
    store.checkpoint().unwrap();
    drop(store);
    let store = Store::open(&dir).unwrap();
    let mut expected = before.clone();
    expected.insert(quad(1, 0).to_string());
    expected.remove(&quad(n, 99).to_string());
    assert_eq!(answers(&store), expected);
    drop(store);

    // About the size of a fresh load of the same quads.
    let fresh_dir = tripletrail_testdir::tempdir("compact-fresh");
    let compacted = terms_bytes(&dir);
    {
        let fresh = Store::open(&fresh_dir).unwrap();
        let quads: Vec<Quad> = Store::open(&dir).unwrap().iter().collect();
        fresh.bulk_load_quads(quads).unwrap();
        fresh.checkpoint().unwrap();
    }
    let fresh = terms_bytes(&fresh_dir);
    assert!(
        compacted as f64 <= fresh as f64 * 1.03,
        "compacted {compacted} bytes, fresh load {fresh}, before {grown}"
    );
    assert!(compacted < grown, "compacted {compacted}, before {grown}");
}

#[test]
fn a_store_without_dead_terms_is_left_as_it_is() {
    let dir = tripletrail_testdir::tempdir("compact-nothing");
    {
        let store = Store::open(&dir).unwrap();
        store
            .bulk_load_quads((0..1000).map(|i| quad(i, 0)))
            .unwrap();
        store.checkpoint().unwrap();
    }
    let current = std::fs::read_to_string(dir.join("CURRENT")).unwrap();
    let report = Store::compact(&dir, &mut |_| {}).unwrap();
    assert_eq!(report.dropped(), 0);
    assert_eq!(report.bytes_after, report.bytes_before);
    assert_eq!(
        std::fs::read_to_string(dir.join("CURRENT")).unwrap(),
        current
    );
}

#[test]
fn compaction_refuses_what_is_not_a_store() {
    let dir = tripletrail_testdir::tempdir("compact-none");
    let e = Store::compact(&dir, &mut |_| {}).unwrap_err();
    assert!(e.to_string().contains("not a TripleTrail store"), "{e}");
}

#[test]
fn compaction_refuses_a_store_open_elsewhere() {
    let dir = tripletrail_testdir::tempdir("compact-locked");
    churned(&dir, 1000, 1);
    let _open = Store::open(&dir).unwrap();
    assert!(Store::compact(&dir, &mut |_| {}).is_err());
}

/// The fixture of an older release (CRS tags, #456): refused while its files are of an older
/// version (compaction would upgrade it with no restore point), compacted after
/// `Store::upgrade`, with the same answers and the upgrade's restore point kept.
#[test]
fn an_older_store_is_compacted_after_its_upgrade() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/crs-tags-0.3.0");
    let dir = tripletrail_testdir::tempdir("compact-fixture");
    copy_dir(&fixture, &dir);
    let before = {
        let store = Store::open(&dir).unwrap();
        let before = answers(&store);
        // A term to drop.
        let q = store.iter().next().unwrap();
        store
            .transaction(|txn| {
                txn.remove(q.as_ref());
                Ok::<_, StoreError>(())
            })
            .unwrap();
        let mut after = before;
        after.remove(&q.to_string());
        after
    };
    let info = Store::store_info(&dir).unwrap();
    assert!(!info.up_to_date(), "{info:?}");
    let before_files = files(&dir);
    let refused = Store::compact(&dir, &mut |_| {}).unwrap_err().to_string();
    assert!(
        refused.contains("not up to date") && refused.contains("store upgrade first"),
        "{refused}"
    );
    assert_eq!(files(&dir), before_files, "a refusal changes nothing");
    Store::upgrade(&dir, &mut |_| {}).unwrap();
    let report = Store::compact(&dir, &mut |_| {}).unwrap();
    assert!(report.dropped() > 0, "{report:?}");
    let store = Store::open(&dir).unwrap();
    assert_eq!(answers(&store), before);
    drop(store);
    let info = Store::store_info(&dir).unwrap();
    assert!(info.up_to_date(), "{info:?}");
    assert!(info.restore_point.is_some(), "{info:?}");
}

/// Every file under `dir` with its bytes, the lock file aside.
fn files(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else if e.file_name() != "LOCK" {
                out.push((e.path(), std::fs::read(e.path()).unwrap()));
            }
        }
    }
    out.sort();
    out
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

#[test]
#[ignore = "run by a_kill_during_compaction_leaves_the_store_whole as a child process"]
fn compact_child() {
    use std::io::Write;
    let Ok(dir) = std::env::var("TRIPLETRAIL_COMPACT_DIR") else {
        return;
    };
    let mut out = std::io::stdout().lock();
    Store::compact(&dir, &mut |line| {
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    })
    .unwrap();
    let _ = writeln!(out, "done");
}

/// A compaction killed (SIGKILL) in each of its steps (reading the quads, sorting them,
/// writing the checkpoint) leaves a store that opens with the same quads and nothing of the
/// unfinished checkpoint, and a later compaction finishes.
#[cfg(unix)]
#[test]
fn a_kill_during_compaction_leaves_the_store_whole() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let template = tripletrail_testdir::tempdir("compact-kill-template");
    churned(&template, 60_000, 10);
    let expected = answers(&Store::open(&template).unwrap());
    let steps = ["reading", "keeping", "writing"];
    let mut rng = 0x2545_f491_4f6c_dd1d_u64;
    let mut killed = 0;
    for round in 0..6 {
        let dir = tripletrail_testdir::tempdir(&format!("compact-kill-{round}"));
        copy_dir(&template, &dir);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "compact_child",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("TRIPLETRAIL_COMPACT_DIR", &dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // Killed a moment after the step of this round starts.
        let step = steps[round % steps.len()];
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let started = lines
            .by_ref()
            .map_while(Result::ok)
            .any(|l| l.contains(step));
        assert!(started, "round {round}: the child did not reach {step}");
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        std::thread::sleep(std::time::Duration::from_millis(rng % 40));
        let _ = child.kill();
        child.wait().unwrap();
        if !lines.map_while(Result::ok).any(|l| l.ends_with("done")) {
            killed += 1;
        }
        let store = Store::open(&dir).unwrap();
        assert_eq!(answers(&store), expected, "round {round}");
        drop(store);
        // Nothing of an unfinished checkpoint is left once the store opened.
        let n = std::fs::read_to_string(dir.join("CURRENT")).unwrap();
        let n: u64 = n.trim().parse().unwrap();
        assert!(
            !dir.join(format!("checkpoint-{}", n + 1)).exists(),
            "round {round}"
        );
        let report = Store::compact(&dir, &mut |_| {}).unwrap();
        let store = Store::open(&dir).unwrap();
        assert_eq!(answers(&store), expected, "round {round}");
        assert_eq!(store.dead_terms(&|| false).unwrap().dead, 0, "{report:?}");
    }
    assert!(killed > 0, "every compaction finished before its kill");
}

/// `Store::compact_online` (#760, DR 0013 §2 and §3): an open store compacted while it
/// serves. A snapshot taken before keeps answering from the data it was taken from (I1);
/// the store answers the same after, with the space of the dead terms given back, and so
/// does the store opened again; writes go on afterwards.
#[test]
fn an_open_store_is_compacted_while_it_serves() {
    use tripletrail_store::{OnlineCompaction, OnlineOutcome};
    let dir = tripletrail_testdir::tempdir("compact-online");
    churned(&dir, 20_000, 10);
    let fresh = tripletrail_testdir::tempdir("compact-online-fresh");
    let store = Store::open(&dir).unwrap();
    let expected = answers(&store);
    {
        let f = Store::open(&fresh).unwrap();
        f.bulk_load_quads(store.iter()).unwrap();
        f.checkpoint().unwrap();
    }
    let before = terms_bytes(&dir);
    let snapshot = store.snapshot();
    let q = quad(1, 0);
    let mut lines = Vec::new();
    let mut swapped = 0;
    let outcome = store
        .compact_online(
            &OnlineCompaction::default(),
            &mut |l| lines.push(l.to_owned()),
            &mut || swapped += 1,
        )
        .unwrap();
    let OnlineOutcome::Compacted(report) = outcome else {
        panic!("{outcome:?} {lines:?}");
    };
    assert_eq!(swapped, 1);
    assert!(report.dropped() > 0, "{report:?}");
    assert_eq!(store.data_epoch(), 1);
    // The snapshot of before reads the old data: its terms and its quads.
    assert_eq!(
        snapshot
            .quads_for_pattern(None, None, None, None)
            .map(|q| q.to_string())
            .collect::<BTreeSet<_>>(),
        expected
    );
    assert_eq!(answers(&store), expected);
    let after = terms_bytes(&dir);
    assert!(
        after * 100 <= terms_bytes(&fresh) * 103,
        "{before} -> {after}, fresh {}",
        terms_bytes(&fresh)
    );
    assert!(
        !dir.join("compact-1").exists()
            && std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with("compact-"))
    );
    // Writes go on, and the store opens again with them.
    store
        .transaction(|txn| {
            txn.insert(q.as_ref());
            Ok::<_, StoreError>(())
        })
        .unwrap();
    let mut expected = expected;
    expected.insert(q.to_string());
    assert_eq!(answers(&store), expected);
    drop((snapshot, store));
    let store = Store::open(&dir).unwrap();
    assert_eq!(answers(&store), expected);
    assert_eq!(store.dead_terms(&|| false).unwrap().dead, 0);
    // With no dead terms, nothing to do.
    let outcome = store
        .compact_online(&OnlineCompaction::default(), &mut |_| {}, &mut || {})
        .unwrap();
    assert!(
        matches!(outcome, OnlineOutcome::NothingToDo(_)),
        "{outcome:?}"
    );
}

/// A compaction of a churned store that calls `meanwhile` once, after it copied the quads and
/// before it catches up with the log: what came of it.
fn compact_with_a_write_meanwhile(
    store: &Store,
    meanwhile: impl FnOnce(),
) -> tripletrail_store::OnlineOutcome {
    let mut meanwhile = Some(meanwhile);
    store
        .compact_online(
            &tripletrail_store::OnlineCompaction::default(),
            &mut |line| {
                if line == "writing the compacted data"
                    && let Some(write) = meanwhile.take()
                {
                    write();
                }
            },
            &mut || {},
        )
        .unwrap()
}

/// A large commit made while an online compaction copies the store is caught up with in many
/// batches (#1597): the quads after it are the store's, and so they are once it opens again.
#[test]
fn a_large_commit_during_an_online_compaction_is_kept() {
    use tripletrail_store::OnlineOutcome;
    let dir = tripletrail_testdir::tempdir("compact-online-large");
    let generation = churned(&dir, 5_000, 3);
    let store = Store::open(&dir).unwrap();
    // 700 changes a batch: a quad's removal and insertion fall in different ones.
    Store::replay_in_batches(700, None);
    let mut expected = BTreeSet::new();
    let outcome = compact_with_a_write_meanwhile(&store, || {
        store
            .transaction(|txn| {
                for (i, &g) in generation.iter().enumerate() {
                    if i % 2 == 0 {
                        txn.remove(quad(i, g).as_ref());
                    }
                }
                for i in 10_000..20_000 {
                    txn.insert(quad(i, 0).as_ref());
                }
                Ok::<_, StoreError>(())
            })
            .unwrap();
        // Each back or gone again in a transaction of its own.
        for (i, &g) in generation.iter().enumerate().take(100) {
            store.insert(&quad(i, g)).unwrap();
            store.remove(&quad(10_000 + i, 0)).unwrap();
        }
        expected = answers(&store);
    });
    Store::replay_in_batches(1 << 18, None);
    assert!(
        matches!(outcome, OnlineOutcome::Compacted(_)),
        "{outcome:?}"
    );
    assert_eq!(expected.len(), 2_500 + 50 + 9_900);
    assert_eq!(answers(&store), expected);
    drop(store);
    assert_eq!(answers(&Store::open(&dir).unwrap()), expected);
}

/// A bulk load, which the log does not hold, and a log no longer there give an online
/// compaction up, and leave the store as it is.
#[test]
fn an_online_compaction_gives_up_when_the_log_cannot_be_followed() {
    use tripletrail_store::OnlineOutcome;
    // More than 100,000 quads: fewer go through the log.
    // With the retired log kept, its entry of the load is read; without, the log is gone.
    for (kept, reason) in [
        (1, "a bulk load came in between"),
        (0, "the log was retired"),
    ] {
        let dir = tripletrail_testdir::tempdir("compact-online-load");
        churned(&dir, 2_000, 3);
        let store = Store::open(&dir).unwrap();
        store.set_log_retention(kept);
        let outcome = compact_with_a_write_meanwhile(&store, || {
            store.insert(&quad(5_000, 0)).unwrap();
            store
                .bulk_load_quads((10_000..110_001).map(|i| quad(i, 0)))
                .unwrap();
        });
        assert!(
            matches!(&outcome, OnlineOutcome::GaveUp(why) if why.contains(reason)),
            "{outcome:?}"
        );
        assert_eq!(store.len(), 2_000 + 1 + 100_001);
    }
}

/// Writes committed while an online compaction runs are all in the result (caught up from
/// the log), and reads answer throughout.
#[test]
fn writes_during_an_online_compaction_are_kept() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tripletrail_store::{OnlineCompaction, OnlineOutcome};
    let dir = tripletrail_testdir::tempdir("compact-online-writes");
    churned(&dir, 20_000, 10);
    let store = Store::open(&dir).unwrap();
    let done = AtomicBool::new(false);
    let written = AtomicUsize::new(0);
    let reads = AtomicUsize::new(0);
    let base = store.len();
    let outcome = std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let mut k = 0;
            while !done.load(Ordering::SeqCst) || k < 50 {
                store
                    .transaction(|txn| {
                        // New terms, a removal and the term of a removed quad again.
                        txn.insert(quad(100_000 + k, 0).as_ref());
                        if k > 0 && k % 3 == 0 {
                            txn.remove(quad(100_000 + k - 1, 0).as_ref());
                        }
                        Ok::<_, StoreError>(())
                    })
                    .unwrap();
                k += 1;
                written.store(k, Ordering::SeqCst);
            }
            k
        });
        let reader = scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                let _r = store.reading();
                let n = store.snapshot().len();
                assert!(n >= base, "{n} < {base}");
                reads.fetch_add(1, Ordering::SeqCst);
            }
        });
        let outcome = store
            .compact_online(&OnlineCompaction::default(), &mut |_| {}, &mut || {})
            .unwrap();
        done.store(true, Ordering::SeqCst);
        let k = writer.join().unwrap();
        reader.join().unwrap();
        (outcome, k)
    });
    let (outcome, k) = outcome;
    assert!(
        matches!(outcome, OnlineOutcome::Compacted(_)),
        "{outcome:?}"
    );
    assert!(reads.load(Ordering::SeqCst) > 0);
    let present = |store: &Store, i: usize| {
        store
            .snapshot()
            .quads_for_pattern(Some(quad(i, 0).subject.as_ref()), None, None, None)
            .count()
            > 0
    };
    let check = |store: &Store| {
        for j in 0..k {
            let removed = j + 1 < k && (j + 1) % 3 == 0;
            assert_eq!(present(store, 100_000 + j), !removed, "write {j} of {k}");
        }
    };
    check(&store);
    drop(store);
    let store = Store::open(&dir).unwrap();
    check(&store);
}

/// Several clients that write without a pause don't make the cutover give up (#1616): neither
/// those that are a read from before they wait for the writer lock, as a server's update
/// requests, nor those that begin one in their transaction, as an engine's writes. All writes
/// are kept.
#[test]
fn an_online_compaction_goes_through_while_several_clients_write() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tripletrail_store::{OnlineCompaction, OnlineOutcome};
    const WRITERS: usize = 6;
    for requests in [WRITERS, 0, WRITERS / 2] {
        let dir = tripletrail_testdir::tempdir("compact-online-writers");
        churned(&dir, 5_000, 10);
        let store = Store::open(&dir).unwrap();
        let base = store.len();
        let done = AtomicBool::new(false);
        let (outcome, written) = std::thread::scope(|scope| {
            let (store, done) = (&store, &done);
            let writers: Vec<_> = (0..WRITERS)
                .map(|w| {
                    scope.spawn(move || {
                        let mut k = 0;
                        while !done.load(Ordering::SeqCst) {
                            let _request = (w < requests).then(|| store.reading());
                            let mut _write = None;
                            store
                                .transaction(|txn| {
                                    _write = Some(store.reading());
                                    // Longer than the rest of the loop: the others wait for
                                    // the lock nearly all the time.
                                    std::thread::sleep(std::time::Duration::from_millis(2));
                                    txn.insert(quad(100_000 * (w + 1) + k, 0).as_ref());
                                    Ok::<_, StoreError>(())
                                })
                                .unwrap();
                            k += 1;
                        }
                        k
                    })
                })
                .collect();
            std::thread::sleep(std::time::Duration::from_millis(100));
            let outcome =
                store.compact_online(&OnlineCompaction::default(), &mut |_| {}, &mut || {});
            done.store(true, Ordering::SeqCst);
            let written: usize = writers.into_iter().map(|w| w.join().unwrap()).sum();
            (outcome.unwrap(), written)
        });
        assert!(
            matches!(outcome, OnlineOutcome::Compacted(_)),
            "{requests} requests: {outcome:?}"
        );
        assert_eq!(store.len(), base + written);
        drop(store);
        assert_eq!(Store::open(&dir).unwrap().len(), base + written);
    }
}

/// Takes reads ([`Store::reading`]) in a loop until `done`: the longest one waited.
fn probe_reads(store: &Store, done: &std::sync::atomic::AtomicBool) -> std::time::Duration {
    let mut worst = std::time::Duration::ZERO;
    while !done.load(std::sync::atomic::Ordering::SeqCst) {
        let started = std::time::Instant::now();
        let reading = store.reading();
        worst = worst.max(started.elapsed());
        drop(reading);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    worst
}

/// A slow read held across the cutover ([`Store::reading`]) makes the compaction give up
/// after its drain time, changing nothing; other reads are not held up meanwhile.
#[test]
fn an_online_compaction_gives_up_while_reads_run() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tripletrail_store::{OnlineCompaction, OnlineOutcome};
    let dir = tripletrail_testdir::tempdir("compact-online-drain");
    churned(&dir, 2_000, 10);
    let store = Store::open(&dir).unwrap();
    let expected = answers(&store);
    let done = AtomicBool::new(false);
    let (outcome, worst) = std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let store = &store;
        let held = scope.spawn(move || {
            let _r = store.reading();
            tx.send(()).unwrap();
            let _ = stop_rx.recv();
        });
        rx.recv().unwrap();
        let done = &done;
        let probe = scope.spawn(move || probe_reads(store, done));
        let options = OnlineCompaction {
            drain: std::time::Duration::from_secs(1),
            ..Default::default()
        };
        let outcome = store
            .compact_online(&options, &mut |_| {}, &mut || panic!("swapped"))
            .unwrap();
        done.store(true, Ordering::SeqCst);
        stop_tx.send(()).unwrap();
        held.join().unwrap();
        (outcome, probe.join().unwrap())
    });
    assert!(
        matches!(&outcome, OnlineOutcome::GaveUp(why) if why.contains("reads")),
        "{outcome:?}"
    );
    // The slow read was waited for without holding the others back.
    assert!(worst < std::time::Duration::from_millis(200), "{worst:?}");
    assert_eq!(store.data_epoch(), 0);
    assert_eq!(answers(&store), expected);
    assert!(
        std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().starts_with("compact-"))
    );
    // Without the read, it goes through.
    let outcome = store
        .compact_online(&OnlineCompaction::default(), &mut |_| {}, &mut || {})
        .unwrap();
    assert!(
        matches!(outcome, OnlineOutcome::Compacted(_)),
        "{outcome:?}"
    );
    assert_eq!(answers(&store), expected);
}

/// A slow read that ends within the drain time is waited for, and the compaction goes
/// through; reads that come meanwhile wait for the cutover itself only, not for the slow
/// one.
///
/// The slow read is held long (2 s) and a probe read may take up to half of it: a probe that
/// waited for the slow read waits for most of it, as the cutover starts long before the slow
/// read ends, while a loaded machine's scheduling delays stay well under a second (#1454: 600
/// ms once, over a 500 ms margin of an 800 ms read).
#[test]
fn an_online_compaction_waits_for_a_slow_read_without_holding_others() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tripletrail_store::{OnlineCompaction, OnlineOutcome};
    const HELD: Duration = Duration::from_millis(2_000);
    let dir = tripletrail_testdir::tempdir("compact-online-slow");
    churned(&dir, 2_000, 10);
    let store = Store::open(&dir).unwrap();
    let expected = answers(&store);
    let done = AtomicBool::new(false);
    let (outcome, worst, waited) = std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        let store = &store;
        let held = scope.spawn(move || {
            let _r = store.reading();
            tx.send(()).unwrap();
            std::thread::sleep(HELD);
        });
        rx.recv().unwrap();
        let held_from = std::time::Instant::now();
        let done = &done;
        let probe = scope.spawn(move || probe_reads(store, done));
        let outcome = store
            .compact_online(&OnlineCompaction::default(), &mut |_| {}, &mut || {})
            .unwrap();
        let waited = held_from.elapsed();
        done.store(true, Ordering::SeqCst);
        held.join().unwrap();
        (outcome, probe.join().unwrap(), waited)
    });
    assert!(
        matches!(outcome, OnlineOutcome::Compacted(_)),
        "{outcome:?}"
    );
    // The compaction waited for the slow read.
    assert!(waited >= HELD - Duration::from_millis(100), "{waited:?}");
    // Held back for the swap only, never for the slow read.
    assert!(worst < HELD / 2, "{worst:?}");
    assert_eq!(store.data_epoch(), 1);
    assert_eq!(answers(&store), expected);
}

#[test]
#[ignore = "run by a_kill_during_an_online_compaction_loses_no_write as a child process"]
fn compact_online_child() {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    let Ok(dir) = std::env::var("TRIPLETRAIL_COMPACT_DIR") else {
        return;
    };
    let store = Store::open(&dir).unwrap();
    let out = std::sync::Mutex::new(std::io::stdout());
    let say = |line: &str| {
        let mut out = out.lock().unwrap();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    };
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut k = 0;
            while !done.load(Ordering::SeqCst) {
                store
                    .transaction(|txn| {
                        txn.insert(quad(200_000 + k, 0).as_ref());
                        Ok::<_, StoreError>(())
                    })
                    .unwrap();
                say(&format!("committed {k}"));
                k += 1;
            }
        });
        let outcome = store
            .compact_online(
                &tripletrail_store::OnlineCompaction::default(),
                &mut |line| say(line),
                &mut || {},
            )
            .unwrap();
        say(&format!("outcome {outcome:?}"));
        done.store(true, Ordering::SeqCst);
    });
    say("done");
}

/// An online compaction killed (SIGKILL) in each of its steps, with writes going on, leaves a
/// store that opens with every write that was committed and nothing of the compaction's
/// scratch directory; a later compaction finishes.
#[cfg(unix)]
#[test]
fn a_kill_during_an_online_compaction_loses_no_write() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let template = tripletrail_testdir::tempdir("compact-online-kill-template");
    churned(&template, 60_000, 10);
    let base = answers(&Store::open(&template).unwrap());
    let steps = ["reading", "keeping", "writing the compacted", "replacing"];
    let mut rng = 0x9e37_79b9_7f4a_7c15_u64;
    let mut killed = 0;
    for round in 0..8 {
        let dir = tripletrail_testdir::tempdir(&format!("compact-online-kill-{round}"));
        copy_dir(&template, &dir);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "compact_online_child",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("TRIPLETRAIL_COMPACT_DIR", &dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let step = steps[round % steps.len()];
        let mut committed = None;
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut started = false;
        for line in lines.by_ref().map_while(Result::ok) {
            if let Some(k) = line
                .rsplit("committed ")
                .next()
                .filter(|_| line.contains("committed "))
            {
                committed = k.trim().parse::<usize>().ok().or(committed);
            }
            if line.contains(step) {
                started = true;
                break;
            }
        }
        assert!(started, "round {round}: the child did not reach {step}");
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        std::thread::sleep(std::time::Duration::from_millis(rng % 30));
        let _ = child.kill();
        child.wait().unwrap();
        let mut finished = false;
        for line in lines.map_while(Result::ok) {
            if let Some(k) = line
                .rsplit("committed ")
                .next()
                .filter(|_| line.contains("committed "))
            {
                committed = k.trim().parse::<usize>().ok().or(committed);
            }
            finished |= line.ends_with("done");
        }
        if !finished {
            killed += 1;
        }
        let store = Store::open(&dir).unwrap();
        let now = answers(&store);
        assert!(now.is_superset(&base), "round {round}");
        if let Some(k) = committed {
            for j in 0..=k {
                assert!(
                    store.contains(quad(200_000 + j, 0).as_ref()),
                    "round {round}: committed write {j} of {k} lost"
                );
            }
        }
        drop(store);
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with("compact-")),
            "round {round}"
        );
        let store = Store::open(&dir).unwrap();
        let outcome = store
            .compact_online(
                &tripletrail_store::OnlineCompaction::default(),
                &mut |_| {},
                &mut || {},
            )
            .unwrap();
        assert!(
            !matches!(outcome, tripletrail_store::OnlineOutcome::GaveUp(_)),
            "{outcome:?}"
        );
        assert_eq!(answers(&store), now, "round {round}");
    }
    assert!(killed > 0, "every compaction finished before its kill");
}

/// The size of the checkpoint is read without waiting for a write (or a bulk load) that holds
/// the writer lock: None meanwhile.
#[test]
fn the_checkpoint_size_never_waits_for_a_write() {
    let dir = tripletrail_testdir::tempdir("compact-size");
    churned(&dir, 200, 1);
    let store = Store::open(&dir).unwrap();
    let (at, bytes) = store.checkpoint_size(std::time::Duration::ZERO).unwrap();
    assert_eq!(at, dir.to_path_buf());
    assert!(bytes > 0);
    store
        .transaction(|_| {
            assert!(store.checkpoint_size(std::time::Duration::ZERO).is_none());
            Ok::<_, tripletrail_store::StoreError>(())
        })
        .unwrap();
    assert!(
        Store::new()
            .checkpoint_size(std::time::Duration::ZERO)
            .is_none()
    );
}

/// An online compaction with little memory for its sort sorts the renumbered quads on disk
/// (#888), in runs of a few thousand quads, and gives the same data as one in memory.
#[test]
fn an_online_compaction_sorts_on_disk_past_its_memory() {
    use tripletrail_store::{OnlineCompaction, OnlineOutcome};
    let dir = tripletrail_testdir::tempdir("compact-online-on-disk");
    churned(&dir, 20_000, 10);
    let store = Store::open(&dir).unwrap();
    let expected = answers(&store);
    assert!(store.len() > 3 * 4096, "more quads than one run holds");
    let mut lines = Vec::new();
    let outcome = store
        .compact_online(
            &OnlineCompaction {
                sort_memory: Some(64 << 10),
                ..OnlineCompaction::default()
            },
            &mut |l| lines.push(l.to_owned()),
            &mut || {},
        )
        .unwrap();
    let OnlineOutcome::Compacted(report) = outcome else {
        panic!("{outcome:?} {lines:?}");
    };
    assert!(report.dropped() > 0, "{report:?}");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("sorting the quads on disk")),
        "{lines:?}"
    );
    assert_eq!(answers(&store), expected);
    drop(store);
    let store = Store::open(&dir).unwrap();
    assert_eq!(answers(&store), expected);
    assert_eq!(store.dead_terms(&|| false).unwrap().dead, 0);
}
