//! Automatic failover (#779, decision record 0012): the members of a cluster keep a lease per
//! dataset, and when the leader goes away, the most advanced member that reaches enough of the
//! others takes the lease and becomes the leader.
//!
//! The lease is in memory (`TestLease`), in a Kubernetes `Lease` when
//! `TRIPLETRAIL_TEST_KUBERNETES` gives the API as `kubectl proxy` serves it
//! (`http://127.0.0.1:8001/default`, #780), or in etcd when `TRIPLETRAIL_TEST_ETCD` gives its URL
//! (CI starts both):
//!
//!     docker run -d -p 2379:2379 gcr.io/etcd-development/etcd:v3.5.17 etcd \
//!       --listen-client-urls http://0.0.0.0:2379 --advertise-client-urls http://127.0.0.1:2379
//!     TRIPLETRAIL_TEST_ETCD=http://127.0.0.1:2379 cargo test -p tripletrail-server --test failover
#![cfg(feature = "replication")]

use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tripletrail_server::failover::kubernetes::KubernetesLease;
use tripletrail_server::failover::{Cluster, LeaseBackend, TestLease, Timing, etcd::EtcdLease};
use tripletrail_server::{Follow, Options, Server};

const TOKEN: &str = "s3cret";

/// A short lease, so that a test takes seconds.
const TIMING: Timing = Timing {
    ttl: Duration::from_millis(1500),
    renew_every: Duration::from_millis(250),
    margin: Duration::from_millis(250),
};

/// A server stopped when dropped.
struct Running {
    handle: tripletrail_server::Handle,
    thread: Option<std::thread::JoinHandle<()>>,
    base: String,
}

impl Running {
    fn stop(&mut self) {
        self.handle.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A new member, on a free port below the ephemeral range (#893): a port that `127.0.0.1:0`
/// gave could be taken, once its member stopped, by another test's server or by the local end
/// of an outgoing connection, so that the member could not come back on it.
fn member(dir: &std::path::Path, sync_timeout: Duration) -> Running {
    use std::hash::{BuildHasher, RandomState};
    let random = RandomState::new();
    for attempt in 0u32.. {
        let port = 20_000 + random.hash_one(attempt) % 12_000;
        match bind(dir, &format!("127.0.0.1:{port}"), sync_timeout) {
            Ok(server) => return start(server),
            Err(e) if attempt < 100 && e.to_lowercase().contains("address already in use") => {
                continue;
            }
            Err(e) => panic!("{e}"),
        }
    }
    unreachable!()
}

/// A member that comes back on its old address: once the stopped one's listener is closed.
fn member_at(dir: &std::path::Path, address: &str, sync_timeout: Duration) -> Running {
    let start_at = Instant::now();
    loop {
        match bind(dir, address, sync_timeout) {
            Ok(server) => return start(server),
            Err(e)
                if start_at.elapsed() < Duration::from_secs(10)
                    && e.to_lowercase().contains("address already in use") =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("{e}"),
        }
    }
}

fn bind(dir: &std::path::Path, address: &str, sync_timeout: Duration) -> Result<Server, String> {
    Server::bind(
        address,
        Vec::new(),
        Options {
            threads: 4,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.to_owned()),
            sync_replicas: 1,
            sync_timeout,
            ..Options::default()
        },
    )
    .map_err(|e| e.to_string())
}

fn start(server: Server) -> Running {
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    let thread = std::thread::spawn(move || server.run_until_stopped());
    Running {
        handle,
        thread: Some(thread),
        base,
    }
}

/// The cluster's lease as the member at `base` sees it: etcd when the environment gives one
/// (under a cluster name of the test's own), else in memory.
fn cluster(shared: &TestLease, name: &str, base: &str) -> Cluster {
    let node = base.to_owned();
    let kubernetes = std::env::var("TRIPLETRAIL_TEST_KUBERNETES").unwrap_or_default();
    let backend: tripletrail_server::failover::Backends =
        match std::env::var("TRIPLETRAIL_TEST_ETCD") {
            _ if !kubernetes.is_empty() => {
                let name = format!("{name}-{}", std::process::id());
                Arc::new(move |dataset: &str| {
                    Ok(Arc::new(KubernetesLease::new(
                        &format!("kubernetes+{kubernetes}"),
                        &name,
                        dataset,
                        &format!("{node}/{dataset}"),
                        Duration::from_millis(500),
                    )?) as Arc<dyn LeaseBackend>)
                })
            }
            Ok(etcd) if !etcd.is_empty() => {
                let name = format!("{name}-{}", std::process::id());
                Arc::new(move |dataset: &str| {
                    Ok(Arc::new(EtcdLease::new(
                        std::slice::from_ref(&etcd),
                        &name,
                        dataset,
                        &format!("{node}/{dataset}"),
                        Duration::from_millis(200),
                    )?) as Arc<dyn LeaseBackend>)
                })
            }
            _ => {
                let shared = shared.clone();
                Arc::new(move |dataset: &str| {
                    Ok(Arc::new(shared.member(&format!("{node}/{dataset}")))
                        as Arc<dyn LeaseBackend>)
                })
            }
        };
    Cluster {
        backend,
        node_url: base.to_owned(),
        timing: TIMING,
        token: Some(TOKEN.to_owned()),
        follow_wait: Duration::from_millis(200),
    }
}

fn admin(method: &str, url: &str) -> ureq::Request {
    ureq::request(method, url)
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .timeout(Duration::from_secs(30))
}

fn write(base: &str, i: usize) -> u16 {
    match ureq::post(&format!("{base}/rail/update"))
        .set("Content-Type", "application/sparql-update")
        .timeout(Duration::from_secs(60))
        .send_string(&format!(
            "INSERT DATA {{ <http://example.com/s{i}> <http://example.com/p> {i} }}"
        )) {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(e) => panic!("{e}"),
    }
}

fn role(base: &str) -> u16 {
    match ureq::get(&format!("{base}/$/role/rail"))
        .timeout(Duration::from_secs(2))
        .call()
    {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(_) => 0,
    }
}

fn count(base: &str) -> Option<u64> {
    let r = ureq::get(&format!("{base}/rail/query"))
        .query("query", "SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }")
        .timeout(Duration::from_secs(2))
        .call()
        .ok()?;
    let v: Value = serde_json::from_str(&r.into_string().ok()?).ok()?;
    v["results"]["bindings"][0]["n"]["value"]
        .as_str()?
        .parse()
        .ok()
}

fn replication(base: &str) -> Value {
    admin("GET", &format!("{base}/$/replication/rail"))
        .timeout(Duration::from_secs(2))
        .call()
        .ok()
        .and_then(|r| serde_json::from_str(&r.into_string().ok()?).ok())
        .unwrap_or(Value::Null)
}

/// Waits until a replica reads `base`'s log on its timeline, so that it acknowledges the next
/// write at once (#976). Just after an election the replicas may still wait to retry a read
/// the new leader refused before it held the lease (up to 1 s), longer than a short
/// `--sync-timeout`: the write would answer 503, as it should when no replica holds it.
fn until_followed(base: &str) {
    until("a replica to read the leader's log", || {
        let v = replication(base);
        v["sync"]["followers"]
            .as_array()
            .is_some_and(|f| f.iter().any(|f| f["timeline"] == v["timeline"]))
    });
}

/// Waits up to 30 s for the member at `base` to hold `n` triples, and says what it and the
/// leader at `leader` hold and how they replicate when it does not (#1145).
fn until_held(base: &str, n: u64, leader: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let held = count(base);
        if held == Some(n) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "waited 30 s for {base} to hold {n} triples: it holds {held:?}, the leader {:?}\n\
             {base}: {}\n{leader}: {}",
            count(leader),
            replication(base),
            replication(leader)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits up to 30 s for `done`.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "waited 30 s for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Three members: `a` serves the dataset as the first leader, `b` and `c` follow it.
fn three(dir: &std::path::Path, test: &str, sync_timeout: Duration) -> Vec<Running> {
    three_sharing(dir, test, sync_timeout, &TestLease::new("-"))
}

/// [`three`], with the lease kept in `shared` (when it is in memory).
fn three_sharing(
    dir: &std::path::Path,
    test: &str,
    sync_timeout: Duration,
    shared: &TestLease,
) -> Vec<Running> {
    let members: Vec<Running> = ["a", "b", "c"]
        .iter()
        .map(|m| member(&dir.join(m), sync_timeout))
        .collect();
    let url = |i: usize| format!("{}/rail", members[i].base);
    let r = admin("POST", &format!("{}/$/datasets", members[0].base))
        .send_form(&[("dbName", "rail"), ("dbType", "disk")])
        .unwrap();
    assert_eq!(r.status(), 200);
    for (i, m) in members.iter().enumerate() {
        let others: Vec<String> = (0..3).filter(|j| *j != i).map(url).collect();
        if i > 0 {
            let mut follow = Follow::parse(
                &format!("rail={}", others[0]),
                Some(TOKEN.to_owned()),
                Duration::from_millis(200),
            )
            .unwrap();
            follow.add_url(&others[1]).unwrap();
            tripletrail_server::follow(&m.handle, &dir.join(["a", "b", "c"][i]), follow).unwrap();
        }
        tripletrail_server::failover::watch(
            &m.handle,
            "rail",
            &others,
            &cluster(shared, test, &m.base),
        )
        .unwrap();
    }
    // The followers copy their first base once `a` is elected.
    until("b and c to copy the dataset", || {
        count(&members[1].base) == Some(0) && count(&members[2].base) == Some(0)
    });
    members
}

#[test]
fn a_follower_takes_over_when_the_leader_stops() {
    let dir = tripletrail_testdir::tempdir("failover-takeover");
    let mut members = three(&dir, "takeover", Duration::from_secs(20));
    until("a to be elected", || role(&members[0].base) == 200);
    for i in 0..5 {
        assert_eq!(write(&members[0].base, i), 200, "write {i}");
    }
    until("b and c to hold the writes", || {
        count(&members[1].base) == Some(5) && count(&members[2].base) == Some(5)
    });
    // Neither replica is promoted by hand: the cluster elects its leader.
    let promote = admin(
        "POST",
        &format!("{}/$/replication/rail/promote", members[1].base),
    )
    .call();
    assert!(
        matches!(promote, Err(ureq::Error::Status(409, _))),
        "{promote:?}"
    );

    let started = Instant::now();
    members[0].stop();
    until("b or c to be elected", || {
        role(&members[1].base) == 200 || role(&members[2].base) == 200
    });
    let took = started.elapsed();
    let (leader, other) = if role(&members[1].base) == 200 {
        (1, 2)
    } else {
        (2, 1)
    };
    assert!(took < Duration::from_secs(10), "{took:?}");
    let v = replication(&members[leader].base);
    assert_eq!(v["role"], "leader", "{v}");
    assert!(v["epoch"].as_u64() >= Some(2), "{v}");
    assert_eq!(v["failover"]["state"], "leader", "{v}");
    // No acknowledged write is lost, and the other replica follows the new leader.
    assert_eq!(count(&members[leader].base), Some(5));
    assert_eq!(write(&members[leader].base, 5), 200);
    until("the other replica to follow the new leader", || {
        count(&members[other].base) == Some(6)
    });
    assert_eq!(role(&members[other].base), 503);
    // The new leader's data is of its own epoch, and the replica's of the new leader's.
    assert_eq!(v["appliedEpoch"], v["epoch"], "{v}");
    let r = replication(&members[other].base);
    assert_eq!(r["appliedEpoch"], v["epoch"], "{r}");
}

#[test]
fn no_leader_without_a_quorum() {
    let dir = tripletrail_testdir::tempdir("failover-quorum");
    let mut members = three(&dir, "quorum", Duration::from_secs(20));
    until("a to be elected", || role(&members[0].base) == 200);
    assert_eq!(write(&members[0].base, 0), 200);
    until("b to hold the write", || count(&members[1].base) == Some(1));
    // The leader and c go: b reaches no one, one member of three, fewer than 3 - 1.
    members[2].stop();
    members[0].stop();
    std::thread::sleep(TIMING.ttl * 3);
    assert_eq!(role(&members[1].base), 503);
    let v = replication(&members[1].base);
    assert_eq!(v["failover"]["state"], "waiting for a quorum", "{v}");
    assert_eq!(v["role"], "follower", "{v}");
}

#[test]
fn a_write_no_replica_holds_answers_503() {
    let dir = tripletrail_testdir::tempdir("failover-strict");
    let mut members = three(&dir, "strict", Duration::from_millis(800));
    until("a to be elected", || role(&members[0].base) == 200);
    assert_eq!(write(&members[0].base, 0), 200);
    until("the replicas to hold the write", || {
        count(&members[1].base) == Some(1) && count(&members[2].base) == Some(1)
    });
    members[1].stop();
    members[2].stop();
    // No replica: each write waits out --sync-timeout and answers 503, never degrading to
    // answering at once.
    for i in 1..3 {
        let started = Instant::now();
        assert_eq!(write(&members[0].base, i), 503, "write {i}");
        assert!(started.elapsed() >= Duration::from_millis(800), "write {i}");
    }
}

#[test]
fn members_with_other_member_lists_are_refused() {
    let dir = tripletrail_testdir::tempdir("failover-members");
    let shared = TestLease::new("-");
    let a = member(&dir.join("a"), Duration::from_secs(1));
    let b = member(&dir.join("b"), Duration::from_secs(1));
    let r = admin("POST", &format!("{}/$/datasets", a.base))
        .send_form(&[("dbName", "rail"), ("dbType", "disk")])
        .unwrap();
    assert_eq!(r.status(), 200);
    tripletrail_server::failover::watch(
        &a.handle,
        "rail",
        &[
            format!("{}/rail", b.base),
            "http://127.0.0.1:9/rail".to_owned(),
        ],
        &cluster(&shared, "members", &a.base),
    )
    .unwrap();
    // b leaves the third member out: a answers with another list.
    let refused = tripletrail_server::failover::watch(
        &b.handle,
        "rail",
        &[format!("{}/rail", a.base)],
        &cluster(&shared, "members", &b.base),
    );
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.contains("another member list")),
        "{refused:?}"
    );
}

/// The members' dataset URLs but the `i`th.
fn others(members: &[String], i: usize) -> Vec<String> {
    (0..members.len())
        .filter(|j| *j != i)
        .map(|j| format!("{}/rail", members[j]))
        .collect()
}

/// Starts the `i`th member of three again, on its old address, as it was started: `a` (0)
/// serves its dataset (the first leader's `--dataset`) unless it rejoined as a follower,
/// `b` and `c` follow the others.
fn restart(
    dir: &std::path::Path,
    test: &str,
    shared: &TestLease,
    bases: &[String],
    i: usize,
    sync_timeout: Duration,
) -> Running {
    let name = ["a", "b", "c"][i];
    let address = bases[i].trim_start_matches("http://");
    let m = member_at(&dir.join(name), address, sync_timeout);
    // As `serve --failover` does: no writes until the dataset is in its cluster.
    m.handle.join_failover_later("rail");
    let others = others(bases, i);
    // As `serve` does: an old leader that rejoined as a follower follows from then on, though
    // its command line names the dataset a --dataset.
    let rejoined =
        tripletrail_server::rejoined_replicas(&dir.join(name)).contains(&"rail".to_owned());
    if i == 0 && !rejoined {
        // Once the stopped server's last threads let go of the store.
        let mut last = None;
        until("a to open its dataset again", || {
            let r = admin("POST", &format!("{}/$/datasets", m.base))
                .query("name", "rail")
                .query("location", dir.join("a").join("rail").to_str().unwrap())
                .call();
            let ok = matches!(&r, Ok(r) if r.status() == 200);
            last = Some(format!("{r:?}"));
            ok
        });
        drop(last);
    } else {
        let mut follow = Follow::parse(
            &format!("rail={}", others[0]),
            Some(TOKEN.to_owned()),
            Duration::from_millis(200),
        )
        .unwrap();
        follow.add_url(&others[1]).unwrap();
        tripletrail_server::follow(&m.handle, &dir.join(name), follow).unwrap();
    }
    tripletrail_server::failover::watch(
        &m.handle,
        "rail",
        &others,
        &cluster(shared, test, &m.base),
    )
    .unwrap();
    m
}

/// #781: the old leader comes back after a follower was elected, and follows it. It held no
/// write past the point the new leader was promoted from, so it reads on from there.
#[test]
fn an_old_leader_that_comes_back_follows_the_new_one() {
    let dir = tripletrail_testdir::tempdir("failover-rejoin");
    let shared = TestLease::new("-");
    let mut members = three_sharing(&dir, "rejoin", Duration::from_secs(20), &shared);
    let bases: Vec<String> = members.iter().map(|m| m.base.clone()).collect();
    until("a to be elected", || role(&bases[0]) == 200);
    for i in 0..5 {
        assert_eq!(write(&bases[0], i), 200, "write {i}");
    }
    until("b and c to hold the writes", || {
        count(&bases[1]) == Some(5) && count(&bases[2]) == Some(5)
    });
    members[0].stop();
    until("b or c to be elected", || {
        role(&bases[1]) == 200 || role(&bases[2]) == 200
    });
    let leader = if role(&bases[1]) == 200 { 1 } else { 2 };
    assert_eq!(write(&bases[leader], 5), 200);

    // a comes back as it was started: serving its dataset. It sees the new leader's epoch
    // and follows it, and takes no writes.
    drop(members.remove(0));
    members.insert(
        0,
        restart(&dir, "rejoin", &shared, &bases, 0, Duration::from_secs(20)),
    );
    until("a to follow the new leader", || count(&bases[0]) == Some(6));
    // A follower now: it refuses writes of its own.
    assert_eq!(role(&bases[0]), 503);
    assert_eq!(write(&bases[0], 99), 405);
    let v = replication(&bases[0]);
    assert_eq!(v["role"], "follower", "{v}");
    assert_eq!(v["failover"]["state"], "following", "{v}");
    // From its own data, without a new base: the new leader was promoted where a's log
    // ended.
    assert!(!dir.join("a").join("rail.r1").exists());
    let new = replication(&bases[leader]);
    assert_eq!(v["epoch"], new["epoch"], "{v}");
    // A write to the new leader reaches it, and it counts for --sync-replicas.
    assert_eq!(write(&bases[leader], 6), 200);
    until("a to hold the next write", || count(&bases[0]) == Some(7));
    // It stays a follower: it no longer runs for leader against the members it follows.
    std::thread::sleep(TIMING.ttl * 2);
    assert_eq!(role(&bases[0]), 503);
    assert_eq!(role(&bases[leader]), 200);
    // Also when it starts again.
    drop(members.remove(0));
    assert_eq!(
        tripletrail_server::rejoined_replicas(&dir.join("a")),
        ["rail"]
    );
    members.insert(
        0,
        restart(&dir, "rejoin", &shared, &bases, 0, Duration::from_secs(20)),
    );
    assert_eq!(write(&bases[leader], 7), 200);
    until("a to hold the write after its restart", || {
        count(&bases[0]) == Some(8)
    });
    assert_eq!(replication(&bases[0])["role"], "follower");
}

/// #781, decision 6: an old leader that holds a write no replica held (never acknowledged)
/// copies a new base from the new leader: nothing of its timeline past the promotion is kept.
#[test]
fn an_old_leader_drops_what_it_wrote_past_the_promotion() {
    let dir = tripletrail_testdir::tempdir("failover-rejoin-ahead");
    let shared = TestLease::new("-");
    let sync = Duration::from_millis(800);
    let mut members = three_sharing(&dir, "ahead", sync, &shared);
    let bases: Vec<String> = members.iter().map(|m| m.base.clone()).collect();
    until("a to be elected", || role(&bases[0]) == 200);
    until_followed(&bases[0]);
    for i in 0..3 {
        assert_eq!(write(&bases[0], i), 200, "write {i}");
    }
    until("b and c to hold the writes", || {
        count(&bases[1]) == Some(3) && count(&bases[2]) == Some(3)
    });
    // The replicas go: a's next write is on its disk, but not acknowledged.
    members[1].stop();
    members[2].stop();
    assert_eq!(write(&bases[0], 100), 503);
    assert_eq!(count(&bases[0]), Some(4));
    members.clear();
    // b and c come back and elect one of them, without a.
    let _b = restart(&dir, "ahead", &shared, &bases, 1, sync);
    let _c = restart(&dir, "ahead", &shared, &bases, 2, sync);
    until("b or c to be elected", || {
        role(&bases[1]) == 200 || role(&bases[2]) == 200
    });
    let leader = if role(&bases[1]) == 200 { 1 } else { 2 };
    until_followed(&bases[leader]);
    assert_eq!(write(&bases[leader], 3), 200);

    let _a = restart(&dir, "ahead", &shared, &bases, 0, sync);
    let has = |base: &str, i: u64| {
        ureq::get(&format!("{base}/rail/query"))
            .query(
                "query",
                &format!("ASK {{ <http://example.com/s{i}> ?p ?o }}"),
            )
            .call()
            .ok()
            .and_then(|r| r.into_string().ok())
            .is_some_and(|b| b.contains("true"))
    };
    // The new leader's four, not a's write that was never acknowledged.
    until("a to hold the new leader's write", || has(&bases[0], 3));
    assert_eq!(replication(&bases[0])["role"], "follower");
    assert_eq!(count(&bases[0]), Some(4));
    assert!(!has(&bases[0], 100));
    let v = replication(&bases[0]);
    assert_eq!(v["failover"]["state"], "following", "{v}");
    // From a new base, in a directory of its own.
    assert!(dir.join("a").join("rail.r1").join("CURRENT").is_file());
}

/// #781 review: writes sent to the old leader while it rejoins never reach its copy. The
/// dataset turns read-only and its store refuses writes before the position it follows from
/// is read, so none of them lands past it.
#[test]
fn writes_to_an_old_leader_while_it_rejoins_are_not_kept() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let dir = tripletrail_testdir::tempdir("failover-rejoin-writes");
    let shared = TestLease::new("-");
    let mut members = three_sharing(&dir, "writes", Duration::from_secs(20), &shared);
    let bases: Vec<String> = members.iter().map(|m| m.base.clone()).collect();
    until("a to be elected", || role(&bases[0]) == 200);
    for i in 0..3 {
        assert_eq!(write(&bases[0], i), 200, "write {i}");
    }
    until("b and c to hold the writes", || {
        count(&bases[1]) == Some(3) && count(&bases[2]) == Some(3)
    });
    drop(members.remove(0));
    until("b or c to be elected", || {
        role(&bases[1]) == 200 || role(&bases[2]) == 200
    });
    let leader = if role(&bases[1]) == 200 { 1 } else { 2 };
    assert_eq!(write(&bases[leader], 3), 200);

    // Eight clients write to a all along its restart and rejoin.
    let stop = Arc::new(AtomicBool::new(false));
    let acknowledged = Arc::new(AtomicUsize::new(0));
    let writers: Vec<_> = (0..8)
        .map(|t| {
            let (stop, acknowledged, base) = (
                Arc::clone(&stop),
                Arc::clone(&acknowledged),
                bases[0].clone(),
            );
            std::thread::spawn(move || {
                let mut i = 1000 * (t + 1);
                while !stop.load(Ordering::SeqCst) {
                    let answer = ureq::post(&format!("{base}/rail/update"))
                        .set("Content-Type", "application/sparql-update")
                        .timeout(Duration::from_secs(30))
                        .send_string(&format!(
                            "INSERT DATA {{ <http://example.com/s{i}> <http://example.com/p> {i} }}"
                        ));
                    if answer.is_ok() {
                        acknowledged.fetch_add(1, Ordering::SeqCst);
                    }
                    i += 1;
                }
            })
        })
        .collect();
    members.insert(
        0,
        restart(&dir, "writes", &shared, &bases, 0, Duration::from_secs(20)),
    );
    until("a to follow the new leader", || {
        replication(&bases[0])["role"] == "follower"
    });
    std::thread::sleep(Duration::from_millis(500));
    stop.store(true, Ordering::SeqCst);
    for w in writers {
        w.join().unwrap();
    }
    // None was acknowledged, and a holds the new leader's data and nothing else.
    assert_eq!(acknowledged.load(Ordering::SeqCst), 0);
    assert_eq!(write(&bases[leader], 4), 200);
    until_held(&bases[0], 5, &bases[leader]);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(count(&bases[0]), count(&bases[leader]));
    assert_eq!(count(&bases[0]), Some(5));
}

/// Three members that all start with the dataset (as the pods of a StatefulSet, which share
/// one environment, do): one is elected, and the two others drop their empty copies and follow
/// it.
#[test]
fn members_that_all_serve_the_dataset_elect_one_leader() {
    let dir = tripletrail_testdir::tempdir("failover-all-seed");
    let shared = TestLease::new("-");
    let members: Vec<Running> = ["a", "b", "c"]
        .iter()
        .map(|m| member(&dir.join(m), Duration::from_secs(20)))
        .collect();
    let url = |i: usize| format!("{}/rail", members[i].base);
    for m in &members {
        let r = admin("POST", &format!("{}/$/datasets", m.base))
            .send_form(&[("dbName", "rail"), ("dbType", "disk")])
            .unwrap();
        assert_eq!(r.status(), 200);
    }
    for (i, m) in members.iter().enumerate() {
        let others: Vec<String> = (0..3).filter(|j| *j != i).map(url).collect();
        tripletrail_server::failover::watch(
            &m.handle,
            "rail",
            &others,
            &cluster(&shared, "all-seed", &m.base),
        )
        .unwrap();
    }
    let leader = || (0..3).find(|i| role(&members[*i].base) == 200);
    until("one member to be elected", || leader().is_some());
    let l = leader().unwrap();
    for i in 0..3 {
        assert_eq!(write(&members[l].base, i), 200, "write {i}");
    }
    until("the others to hold the writes", || {
        (0..3).all(|i| count(&members[i].base) == Some(3))
    });
    assert_eq!((0..3).filter(|i| role(&members[*i].base) == 200).count(), 1);
}
