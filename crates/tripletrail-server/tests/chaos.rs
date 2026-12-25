//! Chaos tests of automatic failover (#782, phase 5 of #14, decision record 0012): a cluster of
//! three `tripletrail serve` processes with the lease in etcd, under the failures failover is
//! for. Every member reaches the others and etcd through a TCP proxy written here, so a test can
//! cut a member off from the network without root.
//!
//! - **kill -9 of the leader:** writes resume within 10 s, and no write answered `200` is lost.
//! - **a partition of the leader** from the other members and etcd: it stops taking writes before
//!   another member takes the lease.
//! - **disk full on a follower:** the cluster goes on taking writes (the other follower holds
//!   them), and the follower catches up once it has room again.
//!
//! They need an etcd (`TRIPLETRAIL_TEST_ETCD`), and are skipped without one. CI runs them in a
//! job of their own (`chaos` in `.github/workflows/ci.yml`), with the follower's small disk a
//! tmpfs (`TRIPLETRAIL_TEST_SMALL_DIR`); without it the disk-full test is skipped:
//!
//!     docker run -d -p 2379:2379 gcr.io/etcd-development/etcd:v3.5.17 etcd \
//!       --listen-client-urls http://0.0.0.0:2379 --advertise-client-urls http://127.0.0.1:2379
//!     sudo mkdir -p /mnt/small && sudo mount -t tmpfs -o size=64m tmpfs /mnt/small
//!     sudo chown "$USER" /mnt/small
//!     TRIPLETRAIL_TEST_ETCD=http://127.0.0.1:2379 TRIPLETRAIL_TEST_SMALL_DIR=/mnt/small \
//!       cargo test -p tripletrail-server --test chaos -- --test-threads 1
#![cfg(all(unix, feature = "replication"))]

use serde_json::Value;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOKEN: &str = "chaos-s3cret";

/// The etcd to keep the lease in, or `None` (the test is skipped).
fn etcd() -> Option<String> {
    match std::env::var("TRIPLETRAIL_TEST_ETCD") {
        Ok(url) if !url.is_empty() => Some(url),
        _ => {
            assert!(
                std::env::var_os("TRIPLETRAIL_CHAOS_REQUIRED").is_none(),
                "TRIPLETRAIL_CHAOS_REQUIRED is set, but TRIPLETRAIL_TEST_ETCD is not"
            );
            eprintln!("skipped: give an etcd with TRIPLETRAIL_TEST_ETCD");
            None
        }
    }
}

/// A free port for a member, below the ephemeral range (#912, as #893 did for the failover
/// tests): a port that `127.0.0.1:0` gave is free again once it is returned, and the proxies
/// this test then binds to `127.0.0.1:0`, or the local end of an outgoing connection, could
/// take it before the member binds it, so that the member never started.
fn free_port() -> u16 {
    use std::hash::{BuildHasher, RandomState};
    let random = RandomState::new();
    (0u32..1000)
        .map(|attempt| 20_000 + (random.hash_one(attempt) % 12_000) as u16)
        .find(|&port| TcpListener::bind(("127.0.0.1", port)).is_ok())
        .expect("a free port below the ephemeral range")
}

/// A TCP proxy from a port of its own to `target`. Cut, it closes every connection it carries
/// and every new one at once: the server behind it, or the one it leads to, is out of reach.
struct Proxy {
    port: u16,
    cut: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// The copying threads running ([`pump`]).
    pumps: Arc<AtomicUsize>,
}

impl Proxy {
    fn new(target: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let cut = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let pumps = Arc::new(AtomicUsize::new(0));
        let (c, s, p) = (Arc::clone(&cut), Arc::clone(&stop), Arc::clone(&pumps));
        std::thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((inbound, _)) => {
                        if c.load(Ordering::SeqCst) {
                            let _ = inbound.shutdown(Shutdown::Both);
                            continue;
                        }
                        let Ok(outbound) = TcpStream::connect_timeout(
                            &target.parse().unwrap(),
                            Duration::from_secs(2),
                        ) else {
                            continue;
                        };
                        let _ = inbound.set_nonblocking(false);
                        pump(
                            inbound.try_clone().unwrap(),
                            outbound.try_clone().unwrap(),
                            &c,
                            &p,
                        );
                        pump(outbound, inbound, &c, &p);
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Self {
            port,
            cut,
            stop,
            pumps,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Cut, it returns once no connection it carried copies anything more (#904): bytes read
    /// just before the cut would otherwise still reach the other side, such as a write the
    /// leader takes right after it is cut off, sent on to a follower that waits for it.
    fn cut(&self, cut: bool) {
        self.cut.store(cut, Ordering::SeqCst);
        if cut {
            let deadline = Instant::now() + Duration::from_secs(5);
            while self.pumps.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.cut(true);
    }
}

/// Copies `from` to `to` on a thread of its own until either side closes or the proxy is cut,
/// counted in `pumps` while it runs.
fn pump(mut from: TcpStream, mut to: TcpStream, cut: &Arc<AtomicBool>, pumps: &Arc<AtomicUsize>) {
    let (cut, pumps) = (Arc::clone(cut), Arc::clone(pumps));
    pumps.fetch_add(1, Ordering::SeqCst);
    std::thread::spawn(move || {
        let _ = from.set_read_timeout(Some(Duration::from_millis(50)));
        let mut buf = [0u8; 16 << 10];
        loop {
            if cut.load(Ordering::SeqCst) {
                break;
            }
            match from.read(&mut buf) {
                Ok(0) => break,
                // Nothing read once the proxy is cut goes on.
                Ok(n) => {
                    if cut.load(Ordering::SeqCst) || to.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
        }
        let _ = from.shutdown(Shutdown::Both);
        let _ = to.shutdown(Shutdown::Both);
        pumps.fetch_sub(1, Ordering::SeqCst);
    });
}

/// A member: a `tripletrail serve` process, the proxy the others reach it through, and the
/// proxy it reaches etcd through.
struct Member {
    name: &'static str,
    port: u16,
    /// Where its output goes (never on the small disk).
    log: PathBuf,
    args: Vec<String>,
    child: Option<Child>,
    /// Others reach this member through it (its `--node-url`).
    inbound: Proxy,
    /// It reaches etcd through it.
    to_etcd: Proxy,
}

impl Member {
    /// This member's own address, not through its proxy: for the test's clients, which are
    /// never cut off.
    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn start(&mut self) {
        // A member that comes back waits for its port, which the closed one may still hold.
        let deadline = Instant::now() + Duration::from_secs(10);
        while TcpListener::bind(("127.0.0.1", self.port)).is_err() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .arg("serve")
            .args(&self.args)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        self.child = Some(child);
    }

    /// kill -9.
    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Cut off from the other members and from etcd (`true`), or back.
    fn partition(&self, cut: bool) {
        self.inbound.cut(cut);
        self.to_etcd.cut(cut);
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Three members of the dataset `rail`: `a` serves it first, `b` and `c` follow; `c` keeps its
/// copy in `c_location` when given (a small disk).
fn cluster(test: &str, dir: &Path, c_location: Option<&Path>) -> Vec<Member> {
    let etcd = etcd().unwrap();
    let etcd_address = etcd
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_owned();
    let names = ["a", "b", "c"];
    let ports: Vec<u16> = names.iter().map(|_| free_port()).collect();
    let inbound: Vec<Proxy> = ports
        .iter()
        .map(|p| Proxy::new(format!("127.0.0.1:{p}")))
        .collect();
    let urls: Vec<String> = inbound
        .iter()
        .map(|p| format!("{}/rail", p.url()))
        .collect();
    let mut members = Vec::new();
    for (i, (name, inbound)) in names.iter().zip(inbound).enumerate() {
        let location = match (i, c_location) {
            (2, Some(small)) => small.to_owned(),
            _ => dir.join(name),
        };
        let to_etcd = Proxy::new(etcd_address.clone());
        let others: Vec<&str> = (0..3)
            .filter(|j| *j != i)
            .map(|j| urls[j].as_str())
            .collect();
        let mut args: Vec<String> = [
            "--bind",
            &format!("127.0.0.1:{}", ports[i]),
            "--location",
            location.to_str().unwrap(),
            "--node-url",
            &inbound.url(),
            "--follow",
            &format!("rail={}", others.join(",")),
            "--follow-token",
            TOKEN,
            "--follow-wait",
            "1",
            "--admin-token",
            TOKEN,
            "--sync-replicas",
            "1",
            "--sync-timeout",
            "5",
            "--failover",
            &to_etcd.url(),
            "--failover-name",
            &format!("chaos-{test}-{}", std::process::id()),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if i == 0 {
            args.extend(["--dataset".to_owned(), "rail".to_owned()]);
        }
        let mut m = Member {
            name,
            port: ports[i],
            log: dir.join(format!("{name}.log")),
            args,
            child: None,
            inbound,
            to_etcd,
        };
        m.start();
        members.push(m);
    }
    // With the members' logs when it takes too long (#904: once in 50 runs, b and c had not
    // copied the dataset after 60 s).
    let deadline = Instant::now() + Duration::from_secs(60);
    while role(&members[0].base()) != 200 {
        assert!(
            Instant::now() < deadline,
            "waited 60 s for a to be elected\n{}",
            logs(&members)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    while count(&members[1].base()).is_none() || count(&members[2].base()).is_none() {
        assert!(
            Instant::now() < deadline,
            "waited 60 s for b and c to copy the dataset\n{}",
            logs(&members)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    members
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

/// The members that answer `200` on `/$/role/rail`.
fn leaders(members: &[Member]) -> Vec<usize> {
    (0..members.len())
        .filter(|i| members[*i].child.is_some() && role(&members[*i].base()) == 200)
        .collect()
}

fn count(base: &str) -> Option<u64> {
    let r = ureq::get(&format!("{base}/rail/query"))
        .query("query", "SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }")
        .timeout(Duration::from_secs(5))
        .call()
        .ok()?;
    let v: Value = serde_json::from_str(&r.into_string().ok()?).ok()?;
    v["results"]["bindings"][0]["n"]["value"]
        .as_str()?
        .parse()
        .ok()
}

/// The numbers of the writes the dataset at `base` holds.
fn held(base: &str) -> BTreeSet<u64> {
    held_now(base).unwrap()
}

/// [`held`], or `None` when `base` gives no answer (while it copies the dataset, say).
fn held_now(base: &str) -> Option<BTreeSet<u64>> {
    let r = ureq::get(&format!("{base}/rail/query"))
        .query("query", "SELECT ?n WHERE { ?s <http://example.com/n> ?n }")
        .timeout(Duration::from_secs(30))
        .call()
        .ok()?;
    let v: Value = serde_json::from_str(&r.into_string().ok()?).ok()?;
    Some(
        v["results"]["bindings"]
            .as_array()?
            .iter()
            .filter_map(|b| b["n"]["value"].as_str()?.parse().ok())
            .collect(),
    )
}

fn replication(base: &str) -> Value {
    ureq::get(&format!("{base}/$/replication/rail"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .timeout(Duration::from_secs(2))
        .call()
        .ok()
        .and_then(|r| serde_json::from_str(&r.into_string().ok()?).ok())
        .unwrap_or(Value::Null)
}

/// Writes the triple of number `n` to `base`: its status (0 when there was no answer).
fn write(base: &str, n: u64) -> u16 {
    match ureq::post(&format!("{base}/rail/update"))
        .set("Content-Type", "application/sparql-update")
        .timeout(Duration::from_secs(15))
        .send_string(&format!(
            "INSERT DATA {{ <http://example.com/w{n}> <http://example.com/n> {n} }}"
        )) {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(_) => 0,
    }
}

fn until(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "waited {limit:?} for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A client that writes all along, to whichever member answers `200` on `/$/role/rail`, and
/// keeps every write answered `200` and when each was answered.
struct Writer {
    stop: Arc<AtomicBool>,
    acknowledged: Arc<Mutex<Vec<(u64, Instant, u16)>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Writer {
    fn start(bases: Vec<String>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let acknowledged = Arc::new(Mutex::new(Vec::new()));
        let next = AtomicU64::new(0);
        let (s, a) = (Arc::clone(&stop), Arc::clone(&acknowledged));
        let thread = std::thread::spawn(move || {
            let mut leader = 0;
            while !s.load(Ordering::SeqCst) {
                let n = next.fetch_add(1, Ordering::SeqCst);
                let base = &bases[leader];
                if write(base, n) == 200 {
                    a.lock().unwrap().push((n, Instant::now(), base_port(base)));
                    continue;
                }
                // Find the leader again.
                if let Some(i) = (0..bases.len()).find(|i| role(&bases[*i]) == 200) {
                    leader = i;
                } else {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
        Self {
            stop,
            acknowledged,
            thread: Some(thread),
        }
    }

    fn acknowledged(&self) -> Vec<(u64, Instant, u16)> {
        self.acknowledged.lock().unwrap().clone()
    }

    fn stop(&mut self) -> Vec<(u64, Instant, u16)> {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
        self.acknowledged()
    }
}

fn base_port(base: &str) -> u16 {
    base.rsplit(':').next().unwrap().parse().unwrap()
}

fn logs(members: &[Member]) -> String {
    members
        .iter()
        .map(|m| format!("--- {} ---\n{}", m.name, m.log()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn kill_9_of_the_leader_loses_no_acknowledged_write() {
    if etcd().is_none() {
        return;
    }
    let dir = tripletrail_testdir::tempdir("chaos-kill");
    let mut members = cluster("kill", &dir, None);
    let bases: Vec<String> = members.iter().map(Member::base).collect();
    let mut writer = Writer::start(bases.clone());
    until("200 writes", Duration::from_secs(60), || {
        writer.acknowledged().len() >= 200
    });

    let killed = Instant::now();
    members[0].kill();
    // Writes resume on another member within 10 s.
    until("a write after the kill", Duration::from_secs(30), || {
        writer
            .acknowledged()
            .iter()
            .any(|(_, at, port)| *at > killed && *port != members[0].port)
    });
    let resumed = writer
        .acknowledged()
        .iter()
        .find(|(_, at, port)| *at > killed && *port != members[0].port)
        .map(|(_, at, _)| at.duration_since(killed))
        .unwrap();
    let more = writer.acknowledged().len() + 100;
    until("100 more writes", Duration::from_secs(60), || {
        writer.acknowledged().len() >= more
    });
    let acknowledged = writer.stop();
    eprintln!("writes resumed {resumed:?} after the kill -9 of the leader");
    assert!(
        resumed < Duration::from_secs(10),
        "writes resumed {resumed:?} after the kill\n{}",
        logs(&members)
    );

    // Every write answered 200 is held by the new leader and the other replica.
    let leader = *leaders(&members).first().expect("a leader");
    let numbers: BTreeSet<u64> = acknowledged.iter().map(|(n, _, _)| *n).collect();
    let on_leader = held(&bases[leader]);
    let lost: Vec<u64> = numbers.difference(&on_leader).copied().collect();
    assert!(
        lost.is_empty(),
        "{} of {} acknowledged writes lost: {lost:?}\n{}",
        lost.len(),
        numbers.len(),
        logs(&members)
    );
    let other = 3 - leader;
    until(
        "the other replica to catch up",
        Duration::from_secs(30),
        || held(&bases[other]).is_superset(&numbers),
    );

    // The killed leader comes back and follows, with every acknowledged write.
    members[0].start();
    until(
        "a to follow the new leader",
        Duration::from_secs(60),
        || {
            replication(&bases[0])["role"] == "follower"
                && count(&bases[0]).is_some_and(|n| n >= numbers.len() as u64)
        },
    );
    assert!(held(&bases[0]).is_superset(&numbers));
    assert_eq!(leaders(&members), [leader]);
}

#[test]
fn a_partitioned_leader_stops_taking_writes_before_another_starts() {
    leader_cut_off("partition", Member::partition, Writes::AllAlong);
}

/// Cut off from etcd only, the leader still reaches its replicas, so they would acknowledge its
/// writes: only its lease's deadline stops it before another member takes the lease.
#[test]
fn a_leader_cut_off_from_etcd_stops_taking_writes_before_another_starts() {
    leader_cut_off(
        "etcd",
        |m: &Member, cut| m.to_etcd.cut(cut),
        Writes::AllAlong,
    );
}

/// One write on each side of the partition (#904): a holds one it never acknowledged, the new
/// leader one of its own, so both hold as many writes when a comes back, and a must still drop
/// its own and take the leader's.
#[test]
fn a_partitioned_leader_drops_the_write_it_never_acknowledged() {
    leader_cut_off("partition-one", Member::partition, Writes::OneEachSide);
}

/// How the clients write while the leader is cut off.
#[derive(Clone, Copy, PartialEq)]
enum Writes {
    /// A client of the old leader writes to it all along, and the new leader takes one.
    AllAlong,
    /// One write to the old leader right after the cut, and one to the new leader.
    OneEachSide,
}

/// Cuts the leader `a` off with `cut`, while a client of `a` writes to it (as `writes` says):
/// `a`'s last `200` must come before the first `200` of another member. Healed, `a` follows the
/// new leader and holds the same writes.
fn leader_cut_off(test: &str, cut: impl Fn(&Member, bool), writes: Writes) {
    if etcd().is_none() {
        return;
    }
    let dir = tripletrail_testdir::tempdir(&format!("chaos-{test}"));
    let members = cluster(test, &dir, None);
    let bases: Vec<String> = members.iter().map(Member::base).collect();
    for n in 0..50 {
        assert_eq!(write(&bases[0], n), 200, "write {n}");
    }

    // A client of a writes to it (it is never cut off from a), and the time of each answer is
    // kept: a's last 200 must come before the first 200 of another member. With one write on
    // each side, it writes once, right after the cut, while a still holds the lease: a applies
    // the write but no replica can acknowledge it.
    let stop = Arc::new(AtomicBool::new(false));
    let last_on_a = Arc::new(Mutex::new(None::<Instant>));
    let client_of_a = |stop: &Arc<AtomicBool>, last: &Arc<Mutex<Option<Instant>>>| {
        let (stop, last, base) = (Arc::clone(stop), Arc::clone(last), bases[0].clone());
        std::thread::spawn(move || {
            let mut n = 1_000_000;
            loop {
                if write(&base, n) == 200 {
                    *last.lock().unwrap() = Some(Instant::now());
                }
                n += 1;
                if writes == Writes::OneEachSide || stop.load(Ordering::SeqCst) {
                    break;
                }
            }
        })
    };
    let mut on_a = (writes == Writes::AllAlong).then(|| client_of_a(&stop, &last_on_a));
    let partitioned = Instant::now();
    cut(&members[0], true);
    if writes == Writes::OneEachSide {
        on_a = Some(client_of_a(&stop, &last_on_a));
    }
    // Another member takes over; it answers writes from then on. The first it answers is the
    // only one it gets.
    let mut first_elsewhere = None;
    let mut n = 2_000_000;
    until("a write to another member", Duration::from_secs(30), || {
        for i in [1, 2] {
            if role(&bases[i]) == 200 && write(&bases[i], n) == 200 {
                first_elsewhere = Some(Instant::now());
                return true;
            }
        }
        n += 1;
        false
    });
    let first_elsewhere = first_elsewhere.unwrap();
    if writes == Writes::AllAlong {
        // Let a's client try a while longer: a takes no write any more.
        std::thread::sleep(Duration::from_secs(3));
    }
    stop.store(true, Ordering::SeqCst);
    on_a.unwrap().join().unwrap();
    let last_on_a = last_on_a.lock().unwrap().unwrap_or(partitioned);
    assert!(
        last_on_a < first_elsewhere,
        "a answered a write {:?} after another member's first\n{}",
        last_on_a.duration_since(first_elsewhere),
        logs(&members)
    );
    assert_eq!(role(&bases[0]), 503);
    if writes == Writes::OneEachSide {
        eprintln!(
            "a holds the write it never acknowledged before it is healed: {}",
            held(&bases[0]).contains(&1_000_000)
        );
    }

    // Healed, a follows the new leader, without the writes it took but never acknowledged: the
    // same writes, not only as many (#904: equal counts can come before a has dropped its own).
    cut(&members[0], false);
    let leader = leaders(&members)[0];
    assert_ne!(leader, 0);
    let mut seen = (None, None);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if replication(&bases[0])["role"] == "follower" {
            seen = (held_now(&bases[0]), held_now(&bases[leader]));
            if seen.0.is_some() && seen.0 == seen.1 {
                break;
            }
        }
        if Instant::now() >= deadline {
            let (on_a, on_leader) = (seen.0.unwrap_or_default(), seen.1.unwrap_or_default());
            panic!(
                "waited 60 s for a to hold the new leader's writes: a holds {:?} that it does \
                 not, it holds {:?} that a does not\n{}",
                on_a.difference(&on_leader).collect::<Vec<_>>(),
                on_leader.difference(&on_a).collect::<Vec<_>>(),
                logs(&members)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if writes == Writes::OneEachSide {
        let on_a = held(&bases[0]);
        assert_eq!(
            on_a.len(),
            51,
            "the first 50 writes and the new leader's one: {on_a:?}"
        );
        assert!(!on_a.contains(&1_000_000));
    }
}

#[test]
fn a_follower_with_a_full_disk_holds_up_nothing_and_catches_up() {
    if etcd().is_none() {
        return;
    }
    let Some(small) = std::env::var_os("TRIPLETRAIL_TEST_SMALL_DIR").map(PathBuf::from) else {
        eprintln!("skipped: give a small file system with TRIPLETRAIL_TEST_SMALL_DIR");
        return;
    };
    let dir = tripletrail_testdir::tempdir("chaos-disk");
    let small = small.join(format!("chaos-{}", std::process::id()));
    std::fs::create_dir_all(&small).unwrap();
    let members = cluster("disk", &dir, Some(&small));
    let bases: Vec<String> = members.iter().map(Member::base).collect();
    for n in 0..20 {
        assert_eq!(write(&bases[0], n), 200, "write {n}");
    }
    until(
        "c to hold the first writes",
        Duration::from_secs(30),
        || count(&bases[2]) == Some(20),
    );

    // c's disk fills up.
    let filler = small.join("filler");
    {
        let mut f = std::fs::File::create(&filler).unwrap();
        let chunk = vec![0u8; 1 << 20];
        while f.write_all(&chunk).is_ok() {}
        let _ = f.sync_all();
    }
    // The cluster goes on: b holds every write.
    let mut acknowledged = Vec::new();
    for n in 20..520 {
        let status = write(&bases[0], n);
        assert_eq!(status, 200, "write {n}\n{}", logs(&members));
        acknowledged.push(n);
    }
    assert_eq!(leaders(&members), [0]);
    until("b to hold the writes", Duration::from_secs(30), || {
        count(&bases[1]) == Some(520)
    });
    // c says it is stuck, still serves what it has, and stays a follower.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !members[2].log().contains("No space left on device") {
        assert!(
            Instant::now() < deadline,
            "c never reported its full disk: {}\n{}",
            replication(&bases[2]),
            members[2].log()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(count(&bases[2]).is_some_and(|n| n < 520));
    assert_eq!(role(&bases[2]), 503);

    // With room again, it catches up.
    std::fs::remove_file(&filler).unwrap();
    until("c to catch up", Duration::from_secs(90), || {
        count(&bases[2]) == Some(520)
    });
    let numbers: BTreeSet<u64> = (0..520).collect();
    assert_eq!(held(&bases[2]), numbers);
    drop(members);
    let _ = std::fs::remove_dir_all(&small);
}

/// One server on a disk that is full: a write is a 507 with nothing written, a stop is clean, a
/// start opens the dataset, and no refused write is in it, nor is an accepted one missing.
#[test]
fn a_full_disk_refuses_writes_and_keeps_none_of_them() {
    let Some(small) = std::env::var_os("TRIPLETRAIL_TEST_SMALL_DIR").map(PathBuf::from) else {
        eprintln!("skipped: give a small file system with TRIPLETRAIL_TEST_SMALL_DIR");
        return;
    };
    const BATCH: usize = 5_000;
    let dir = tripletrail_testdir::tempdir("full-disk");
    let small = small.join(format!("full-{}", std::process::id()));
    std::fs::create_dir_all(&small).unwrap();
    let log = dir.join("log");
    let port = free_port();
    let base = format!("http://127.0.0.1:{port}");
    let start = || {
        let out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .args(["serve", "--dataset", "d", "--bind"])
            .arg(format!("127.0.0.1:{port}"))
            .arg("--location")
            .arg(&small)
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(120);
        while ureq::get(&format!("{base}/d/query"))
            .query("query", "ASK {}")
            .call()
            .is_err()
        {
            let log = || std::fs::read_to_string(&log).unwrap();
            assert!(child.try_wait().unwrap().is_none(), "it ended:\n{}", log());
            assert!(Instant::now() < deadline, "it did not open:\n{}", log());
            std::thread::sleep(Duration::from_millis(50));
        }
        child
    };
    let stop = |mut child: Child| {
        let sent = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
        let ended = child.wait().unwrap();
        let log = std::fs::read_to_string(&log).unwrap();
        assert!(
            ended.success() && !log.contains("panicked"),
            "{ended}\n{log}"
        );
    };
    let triples = || -> usize {
        ureq::get(&format!("{base}/d/query"))
            .query("query", "SELECT (COUNT(*) AS ?n) { ?s ?p ?o }")
            .set("Accept", "text/csv")
            .call()
            .unwrap()
            .into_string()
            .unwrap()
            .lines()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap()
    };
    let write = |n: usize| -> (u16, String) {
        let body: String = (0..BATCH)
            .map(|i| format!("<http://e/s{n}_{i}> <http://e/p> \"value {n} {i}\" .\n"))
            .collect();
        match ureq::post(&format!("{base}/d/data?default"))
            .set("Content-Type", "application/n-triples")
            .send_string(&body)
        {
            Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };

    let child = start();
    // A few MB of room, then none.
    let filler = small.join("filler");
    {
        let mut f = std::fs::File::create(&filler).unwrap();
        let chunk = vec![0u8; 1 << 20];
        while f.write_all(&chunk).is_ok() {}
        let _ = f.sync_all();
        let len = f.metadata().unwrap().len();
        f.set_len(len.saturating_sub(12 << 20)).unwrap();
    }
    let (mut accepted, mut refused) = (0, 0);
    for n in 0..60 {
        match write(n) {
            (204, _) | (201, _) => accepted += BATCH,
            (507, text) => {
                assert!(text.contains("disk is full"), "{text}");
                refused += 1;
            }
            (code, text) => panic!("{code}: {text}"),
        }
    }
    assert!(refused > 3 && accepted > 0, "{refused} {accepted}");
    assert_eq!(triples(), accepted);
    stop(child);
    // Still full: it opens, with what it accepted.
    let child = start();
    assert_eq!(triples(), accepted);
    // With room again, it writes on without a restart.
    std::fs::remove_file(&filler).unwrap();
    assert!(write(1_000).0 < 300);
    stop(child);
    let child = start();
    assert_eq!(triples(), accepted + BATCH);
    stop(child);
    let _ = std::fs::remove_dir_all(&small);
}
