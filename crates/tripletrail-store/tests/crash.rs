//! Crash recovery: a child process writes transactions and checkpoints to an on-disk store
//! and is killed (SIGKILL) at a random moment, again and again. After every kill the store
//! must open and hold exactly the transactions up to some point: none torn in half
//! (atomicity), none lost that the child had seen committed (durability).
//!
//! The child is this test binary again, running the ignored `crash_child` test with
//! `TRIPLETRAIL_CRASH_DIR` set. `TRIPLETRAIL_CRASH_ROUNDS` sets the number of kills (default 20).

use oxigraph::model::{GraphNameRef, Literal, NamedNode, Quad};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use tripletrail_store::Store;

/// Each transaction inserts two quads and, every fifth one, removes one inserted earlier.
fn quad(i: u64, part: &str) -> Quad {
    Quad::new(
        NamedNode::new_unchecked(format!("http://example.com/t{i}")),
        NamedNode::new_unchecked(format!("http://example.com/{part}")),
        Literal::from(i as i64),
        GraphNameRef::DefaultGraph,
    )
}

/// The store's quads after transactions `0..k`.
fn expected(k: u64) -> BTreeSet<String> {
    let mut quads = BTreeSet::new();
    for i in 0..k {
        quads.insert(quad(i, "a").to_string());
        quads.insert(quad(i, "b").to_string());
        if i % 5 == 4 {
            quads.remove(&quad(i - 2, "a").to_string());
        }
    }
    quads
}

/// The number of transactions a store holds (the `b` quads are never removed), after
/// checking that it holds exactly those.
fn recovered(dir: &Path) -> u64 {
    let store = Store::open(dir).expect("the store opens after a crash");
    let quads: BTreeSet<String> = store.iter().map(|q| q.to_string()).collect();
    let k = quads.iter().filter(|q| q.contains("/b>")).count() as u64;
    assert_eq!(quads, expected(k), "the store after {k} transactions");
    k
}

#[test]
#[ignore = "run by crash_recovery as a child process"]
fn crash_child() {
    let Ok(dir) = std::env::var("TRIPLETRAIL_CRASH_DIR") else {
        return;
    };
    let store = Store::open(&dir).unwrap();
    let mut i = store
        .iter()
        .filter(|q| q.predicate.as_str().ends_with("/b"))
        .count() as u64;
    let mut out = std::io::stdout().lock();
    loop {
        store
            .transaction(|t| {
                t.insert(&quad(i, "a"));
                t.insert(&quad(i, "b"));
                if i % 5 == 4 {
                    t.remove(&quad(i - 2, "a"));
                }
                Ok::<_, tripletrail_store::StoreError>(())
            })
            .unwrap();
        // Committed: the parent may now count on it.
        writeln!(out, "{i}").unwrap();
        out.flush().unwrap();
        if i % 25 == 24 {
            store.checkpoint().unwrap();
        }
        i += 1;
    }
}

#[cfg(unix)]
#[test]
fn crash_recovery() {
    let dir = tripletrail_testdir::tempdir("store-crash");
    let rounds: u64 = std::env::var("TRIPLETRAIL_CRASH_ROUNDS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(20);
    let mut rng = 0x2545_f491_4f6c_dd1d_u64;
    let mut seen = 0;
    for round in 0..rounds {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "crash_child",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("TRIPLETRAIL_CRASH_DIR", &dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // Read what the child reports as committed until it dies.
        let stdout = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .filter_map(|l| l.trim().parse::<u64>().ok())
                .last()
        });
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        std::thread::sleep(Duration::from_millis(30 + rng % 300));
        child.kill().unwrap(); // SIGKILL
        child.wait().unwrap();
        let committed = reader.join().unwrap();
        let k = recovered(&dir);
        if let Some(last) = committed {
            assert!(
                k > last,
                "round {round}: transaction {last} was committed but the store has {k}"
            );
        }
        assert!(k >= seen, "round {round}: {k} transactions after {seen}");
        seen = k;
    }
    assert!(seen > 0, "the child never committed anything");
}

/// #1562: an open replays the write-ahead log from the file in batches, with the same quads as
/// the writes left, and an open that stops part way (as a crash would) changes nothing, so the
/// next one replays the whole log again. A writable open whose log is past the checkpoint size
/// folds it, and a read-only one leaves it.
#[test]
fn a_log_replays_in_batches_and_again_after_a_stop() {
    let dir = tripletrail_testdir::tempdir("replay-batches");
    let snapshot =
        |store: &Store| -> BTreeSet<String> { store.iter().map(|q| q.to_string()).collect() };
    let want = {
        let store = Store::open(&dir).unwrap();
        // Small transactions, with removes of quads from earlier ones.
        for i in 0..40 {
            store
                .transaction(|t| -> Result<(), tripletrail_store::StoreError> {
                    t.insert(quad(i, "a").as_ref());
                    t.insert(quad(i, "b").as_ref());
                    if i % 5 == 4 {
                        t.remove(quad(i - 2, "a").as_ref());
                    }
                    Ok(())
                })
                .unwrap();
        }
        // One large transaction across many batches: adds, and removes of earlier quads.
        store
            .transaction(|t| -> Result<(), tripletrail_store::StoreError> {
                for i in 100..200 {
                    t.insert(quad(i, "c").as_ref());
                }
                for i in 0..20 {
                    t.remove(quad(i, "b").as_ref());
                }
                Ok(())
            })
            .unwrap();
        snapshot(&store)
    };
    let log = || {
        std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("wal-"))
            .map(|e| e.metadata().unwrap().len())
            .sum::<u64>()
    };
    let logged = log();
    assert!(logged > 0, "the writes are in the log");

    // Stopped after the third batch of seven changes: an error, and nothing changed on disk,
    // even with the log past the checkpoint size (closing the store that stopped must not
    // fold the part it replayed).
    let files = || {
        let mut names: Vec<String> = std::fs::read_dir(dir.join(""))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("wal-") || n.starts_with("checkpoint-") || n == "CURRENT")
            .collect();
        names.sort();
        names
    };
    let before = files();
    Store::checkpoint_log_size_at_open(0);
    Store::replay_in_batches(7, Some(3));
    assert!(Store::open(&dir).is_err());
    assert_eq!((log(), files()), (logged, before.clone()));
    // The same stop as a panic inside a batch's commit.
    Store::replay_in_batches(7, Some(3));
    Store::replay_stop_panics();
    let opened = std::panic::catch_unwind(|| Store::open(&dir).map(drop));
    assert!(opened.is_err(), "the replay panicked");
    assert_eq!((log(), files()), (logged, before.clone()));
    // A damaged line half way through the log: the open fails the same way.
    let wal = dir.join(before.iter().find(|n| n.starts_with("wal-")).unwrap());
    let text = std::fs::read(&wal).unwrap();
    let mut damaged = text.clone();
    let half = damaged.len() / 2;
    let line = half + damaged[half..].iter().position(|&b| b == b'\n').unwrap() + 1;
    damaged.splice(
        line..line,
        b"+ <http://example.com/broken .\n".iter().copied(),
    );
    std::fs::write(&wal, &damaged).unwrap();
    Store::replay_in_batches(7, None);
    assert!(Store::open(&dir).is_err());
    assert_eq!(files(), before);
    assert_eq!(std::fs::read(&wal).unwrap(), damaged);
    std::fs::write(&wal, &text).unwrap();
    Store::replay_in_batches(7, None);
    Store::checkpoint_log_size_at_open(u64::MAX);
    {
        let store = Store::open(&dir).unwrap();
        assert_eq!(snapshot(&store), want);
    }
    assert_eq!(log(), logged);
    {
        let store = Store::open_read_only(&dir).unwrap();
        assert_eq!(snapshot(&store), want);
    }
    assert_eq!(log(), logged);

    // Past the checkpoint size: the open folds the log into a checkpoint.
    Store::checkpoint_log_size_at_open(0);
    {
        let store = Store::open(&dir).unwrap();
        assert_eq!(snapshot(&store), want);
    }
    assert_eq!(log(), 0);
    Store::replay_in_batches(1 << 18, None);
    Store::checkpoint_log_size_at_open(256 << 20);
    let store = Store::open(&dir).unwrap();
    assert_eq!(snapshot(&store), want);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
