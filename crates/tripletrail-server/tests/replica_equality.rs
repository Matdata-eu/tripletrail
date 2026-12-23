//! A replica's whole content equals its leader's (#1608), whatever happened on the way. From a
//! seed, a leader takes random writes (small updates, transactions of many reads of the log,
//! bulk loads, `COPY`, `MOVE`, `DROP`) while it checkpoints and compacts; a proxy cuts the
//! replica off at random points, and both servers are stopped, some with `kill -9`, and started
//! again. Then the writes stop, and the replica must catch up in time, hold every quad the
//! leader holds and no other, and give the same answer to a spatial query. While the leader
//! takes no writes, a replica that says it is caught up must be.
//!
//! A failure names the seed. The seed gives the same writes, cuts and stops in the same order;
//! where they fall in the replica's work also depends on the machine's timing.
//!
//! - `REPLICA_EQUALITY_SEED=n` runs that seed alone.
//! - `REPLICA_EQUALITY_SECONDS=s` goes on with new seeds for `s` seconds ([`SHORT`] without).
//! - `REPLICA_EQUALITY_QUADS=n` starts with one transaction of `n` quads (about 140 bytes of
//!   log each: 9,000,000 is more than 1 GiB). Give it a release build, and memory.
//! - `REPLICA_EQUALITY_EXE=path` runs that `tripletrail` rather than the one built here.
#![cfg(all(feature = "replication", unix))]

#[path = "support/listening.rs"]
mod listening;

use serde_json::Value;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOKEN: &str = "s3cret";
/// What a replica asks for per read of the log. The proxy asks for less, in as many digits, so
/// that a transaction of a few thousand quads takes many reads.
const FULL_READ: &str = "max=16777216";
/// More quads than this in one upload is a bulk load, which the log does not hold.
const BULK: usize = 100_000;
const GRAPHS: usize = 5;
/// The seeds of a short run. Each finds the replica that read on past a bulk load whose base it
/// failed to copy (#1603), with that fix undone.
const SHORT: [u64; 2] = [6, 8];

/// A seeded xorshift generator.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn between(&mut self, from: usize, to: usize) -> usize {
        from + self.below(to - from)
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
    fn millis(&mut self, from: usize, to: usize) -> Duration {
        Duration::from_millis(self.between(from, to) as u64)
    }
}

/// How the proxy carries what it carries, changed by the test as it goes.
#[derive(Default)]
struct Carrying {
    /// Cut everything after this many more bytes to the replica, for so long.
    cut_after: Option<(usize, Duration)>,
    /// Cut off until then.
    until: Option<Instant>,
    /// Cuts so far: a connection of before a cut is closed.
    cuts: usize,
}

/// The way from the replica to its leader, whose port changes with each start.
struct Proxy {
    port: u16,
    leader: Arc<AtomicU16>,
    carrying: Arc<Mutex<Carrying>>,
    /// Reads of the log made shorter ([`FULL_READ`]).
    shortened: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl Proxy {
    fn new(read: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let proxy = Self {
            port,
            leader: Arc::default(),
            carrying: Arc::default(),
            shortened: Arc::default(),
            stop: Arc::default(),
        };
        let (leader, carrying) = (Arc::clone(&proxy.leader), Arc::clone(&proxy.carrying));
        let (shortened, stop) = (Arc::clone(&proxy.shortened), Arc::clone(&proxy.stop));
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let Ok((replica, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let cuts = {
                    let c = carrying.lock().unwrap();
                    if c.until.is_some_and(|t| Instant::now() < t) {
                        continue;
                    }
                    c.cuts
                };
                let Ok(leader) = TcpStream::connect(("127.0.0.1", leader.load(Ordering::SeqCst)))
                else {
                    continue;
                };
                replica.set_nonblocking(false).unwrap();
                // Without it each read of the log waits 40 ms for an acknowledgement.
                let _ = replica.set_nodelay(true);
                let _ = leader.set_nodelay(true);
                let (from, to) = (replica.try_clone().unwrap(), leader.try_clone().unwrap());
                let (c, s) = (Arc::clone(&carrying), Arc::clone(&stop));
                let shortened = Arc::clone(&shortened);
                std::thread::spawn(move || {
                    pump(from, to, &c, cuts, &s, |bytes| {
                        shortened.fetch_add(shorten(bytes, read), Ordering::SeqCst);
                        bytes.len()
                    });
                });
                let (c, s) = (Arc::clone(&carrying), Arc::clone(&stop));
                std::thread::spawn(move || {
                    pump(leader, replica, &c, cuts, &s, |bytes| {
                        let mut c = c.lock().unwrap();
                        let Some((left, long)) = c.cut_after else {
                            return bytes.len();
                        };
                        if bytes.len() < left {
                            c.cut_after = Some((left - bytes.len(), long));
                            return bytes.len();
                        }
                        c.cut_after = None;
                        c.until = Some(Instant::now() + long);
                        c.cuts += 1;
                        left
                    });
                });
            }
        });
        proxy
    }

    fn cut_after(&self, bytes: usize, long: Duration) {
        self.carrying.lock().unwrap().cut_after = Some((bytes, long));
    }

    /// Nothing is cut from now on.
    fn mend(&self) {
        let mut c = self.carrying.lock().unwrap();
        c.cut_after = None;
        c.until = None;
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Copies `from` to `to` until either closes or a cut. `pass` sees the bytes of each read, may
/// change them, and says how many go on.
fn pump(
    mut from: TcpStream,
    mut to: TcpStream,
    carrying: &Mutex<Carrying>,
    cuts: usize,
    stop: &AtomicBool,
    pass: impl Fn(&mut [u8]) -> usize,
) {
    from.set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let mut buf = [0u8; 16 << 10];
    while !stop.load(Ordering::SeqCst) && carrying.lock().unwrap().cuts == cuts {
        match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let n = pass(&mut buf[..n]);
                if to.write_all(&buf[..n]).is_err() {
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
}

/// Makes the reads of the log asked for in `request` `read` bytes long; how many there were.
fn shorten(request: &mut [u8], read: usize) -> usize {
    let short = format!("max={read:0width$}", width = FULL_READ.len() - 4);
    let mut found = 0;
    for i in 0..request.len().saturating_sub(FULL_READ.len()) {
        if request[i..].starts_with(FULL_READ.as_bytes()) {
            request[i..i + short.len()].copy_from_slice(short.as_bytes());
            found += 1;
        }
    }
    found
}

/// A `tripletrail serve` that is stopped and started again.
struct Node {
    name: &'static str,
    args: Vec<String>,
    running: Option<(Child, Receiver<String>)>,
    port: u16,
    /// What it said on standard error before its last start.
    said: Vec<String>,
}

impl Node {
    fn new(name: &'static str, args: Vec<String>) -> Self {
        let mut node = Self {
            name,
            args,
            running: None,
            port: 0,
            said: Vec::new(),
        };
        node.start();
        node
    }

    fn start(&mut self) {
        let exe = std::env::var("REPLICA_EQUALITY_EXE")
            .unwrap_or_else(|_| env!("CARGO_BIN_EXE_tripletrail").to_owned());
        let started = listening::spawn(
            Command::new(exe)
                .args(["serve", "--bind", "127.0.0.1:0", "--admin-token", TOKEN])
                .args(&self.args)
                .env_remove("TRIPLETRAIL_STORE")
                .stdout(Stdio::null()),
        );
        self.port = started.port;
        self.running = Some((started.child, started.lines));
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Until its datasets are open.
    fn wait_ready(&self) {
        let ready = format!("{}/$/ready", self.base());
        let deadline = Instant::now() + Duration::from_secs(300);
        while request("GET", &ready).call().is_err() {
            assert!(Instant::now() < deadline, "{} is not ready", self.name);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Stops it: `kill -9`, or as an operator would, which checkpoints.
    fn stop(&mut self, kill: bool) {
        let Some((mut child, lines)) = self.running.take() else {
            return;
        };
        if kill {
            let _ = child.kill();
        } else {
            let id = child.id().to_string();
            assert!(
                Command::new("kill")
                    .args(["-TERM", &id])
                    .status()
                    .unwrap()
                    .success()
            );
            let deadline = Instant::now() + Duration::from_secs(300);
            while child.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline, "{} does not stop", self.name);
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let _ = child.wait();
        self.said.extend(lines.iter());
    }

    /// The last lines it said.
    fn log(&mut self) -> String {
        if let Some((_, lines)) = &self.running {
            self.said.extend(lines.try_iter());
        }
        let from = self.said.len().saturating_sub(40);
        format!("--- {}\n{}\n", self.name, self.said[from..].join("\n"))
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop(true);
    }
}

fn request(method: &str, url: &str) -> ureq::Request {
    ureq::request(method, url)
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .timeout(Duration::from_secs(1800))
}

fn json(r: ureq::Response) -> Value {
    serde_json::from_reader(r.into_reader()).unwrap()
}

/// Sends an update; `Err` when it was refused or there was no answer.
fn update(base: &str, text: &str) -> Result<(), String> {
    request("POST", &format!("{base}/ds/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(text)
        .map(drop)
        .map_err(|e| match e {
            ureq::Error::Status(code, r) => {
                format!("{code}: {}", r.into_string().unwrap_or_default())
            }
            e => e.to_string(),
        })
}

/// Where the leader's log ends: its timeline, generation and length.
fn position(base: &str) -> (String, u64, u64) {
    let v = json(
        request("GET", &format!("{base}/$/replication/ds"))
            .call()
            .unwrap(),
    );
    (
        v["timeline"].as_str().unwrap().to_owned(),
        v["generation"].as_u64().unwrap(),
        v["length"].as_u64().unwrap(),
    )
}

/// The replica's status, `Null` while it has none.
fn replica(base: &str) -> Value {
    request("GET", &format!("{base}/$/status"))
        .call()
        .map_or(Value::Null, |r| json(r)["datasets"]["ds"]["replica"].take())
}

/// Whether the replica says it holds everything its leader has.
fn says_caught_up(replica: &Value) -> bool {
    replica["state"] == "following"
        && replica["error"].is_null()
        && replica["behindBytes"] == 0
        && replica["lagSeconds"] == 0.0
}

/// Every quad of the dataset, one N-Quads line each.
fn quads(base: &str) -> impl Iterator<Item = String> {
    let r = request("GET", &format!("{base}/ds/data"))
        .set("Accept", "application/n-quads")
        .call()
        .unwrap();
    BufReader::new(r.into_reader())
        .lines()
        .map(|line| line.unwrap())
        .filter(|line| !line.is_empty())
}

fn hash(line: &str, salt: u8) -> u64 {
    let mut h = DefaultHasher::new();
    (salt, line).hash(&mut h);
    h.finish()
}

/// How many quads the dataset holds, and a digest of them all in any order.
fn digest(base: &str) -> (u64, u64, u64) {
    quads(base).fold((0, 0, 0), |(n, a, b), line| {
        (
            n + 1,
            a.wrapping_add(hash(&line, 0)),
            b.wrapping_add(hash(&line, 1)),
        )
    })
}

/// The first quads of `a` that `b` does not hold, and how many there are.
fn missing(a: &str, b: &str) -> String {
    let held: HashSet<u64> = quads(b).map(|line| hash(&line, 0)).collect();
    let mut n = 0;
    let mut out = String::new();
    for line in quads(a).filter(|line| !held.contains(&hash(line, 0))) {
        n += 1;
        if n <= 5 {
            write!(out, "\n  {line}").unwrap();
        }
    }
    format!("{n}{out}")
}

/// The points within a box: how many, and which first.
fn within(base: &str) -> Value {
    let query = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
        PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
        SELECT ?s ?w WHERE { ?s geo:asWKT ?w FILTER(geof:sfWithin(?w,
          \"POLYGON((2 2, 7 2, 7 7, 2 7, 2 2))\"^^geo:wktLiteral)) } ORDER BY ?s ?w";
    json(
        request("GET", &format!("{base}/ds/query"))
            .query("query", query)
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap(),
    )["results"]
        .take()
}

fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// A quad of a small set, so that updates keep adding, finding and removing the same ones.
fn quad(rng: &mut Rng) -> String {
    let s = rng.below(400);
    let triple = match rng.below(5) {
        0 => format!(
            "<http://example.com/s{s}> <http://www.opengis.net/ont/geosparql#asWKT> \"POINT({}.{} {}.{})\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .",
            rng.below(10),
            rng.below(10),
            rng.below(10),
            rng.below(10)
        ),
        1 => format!(
            "<http://example.com/s{s}> <http://example.com/label> \"né \\\"{}\\\"\\n\"@fr .",
            rng.below(50)
        ),
        2 => format!(
            "<http://example.com/s{s}> <http://example.com/next> <http://example.com/s{}> .",
            rng.below(400)
        ),
        _ => format!(
            "<http://example.com/s{s}> <http://example.com/p{}> {} .",
            rng.below(4),
            rng.below(100)
        ),
    };
    if rng.chance(40) {
        format!("GRAPH {} {{ {triple} }}", graph(rng))
    } else {
        triple
    }
}

fn graph(rng: &mut Rng) -> String {
    format!("<http://example.com/g{}>", rng.below(GRAPHS))
}

/// An insert of `n` quads, or a few more, from a short text.
fn long_insert(rng: &mut Rng, n: usize) -> String {
    let side = (n as f64).sqrt().ceil() as usize;
    let first = rng.below(1000);
    let numbers = |from: usize| -> String {
        (from..from + side)
            .map(|i| format!("{i} "))
            .collect::<String>()
    };
    let to = graph(rng);
    format!(
        "INSERT {{ GRAPH {to} {{ ?s <http://example.com/long> ?b }} }} WHERE {{
           VALUES ?a {{ {} }} VALUES ?b {{ {} }}
           BIND(IRI(CONCAT(\"http://example.com/long/\", STR(?a))) AS ?s) }}",
        numbers(first),
        numbers(0)
    )
}

/// A leader, a proxy and a replica, in a folder of their own.
struct Pair {
    seed: u64,
    rng: Rng,
    // Dropped (killed) before the folder is removed.
    leader: Node,
    follower: Node,
    proxy: Proxy,
    /// The leader's running compactions.
    tasks: Vec<String>,
    /// What was done, for a failure.
    done: Vec<String>,
    dir: PathBuf,
}

impl Pair {
    fn new(seed: u64, dir: &Path, very_long: bool) -> Self {
        let mut rng = Rng::new(seed);
        let args = |args: &[&str]| args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let read = [16 << 10, 64 << 10, 1 << 20][rng.below(3)];
        // A very long transaction makes the leader checkpoint: its log must stay.
        let keep = ["0", "1", "3"][if very_long { 2 } else { rng.below(3) }];
        let proxy = Proxy::new(read);
        let leader = Node::new(
            "leader",
            args(&[
                "--location",
                dir.join("leader").to_str().unwrap(),
                "--dataset",
                "ds",
                "--keep-logs",
                keep,
            ]),
        );
        leader.wait_ready();
        proxy.leader.store(leader.port, Ordering::SeqCst);
        let follower = Node::new(
            "follower",
            args(&[
                "--location",
                dir.join("follower").to_str().unwrap(),
                "--follow",
                &format!("ds=http://127.0.0.1:{}/ds", proxy.port),
                "--follow-token",
                TOKEN,
                "--follow-wait",
                "1",
            ]),
        );
        Self {
            seed,
            rng,
            leader,
            follower,
            proxy,
            tasks: Vec::new(),
            done: vec![format!("reads of {read} bytes, --keep-logs {keep}")],
            dir: dir.to_owned(),
        }
    }

    fn fail(&mut self, why: &str) -> ! {
        let status = replica(&self.follower.base());
        panic!(
            "{why}\nseed {} (REPLICA_EQUALITY_SEED={})\nreplica: {status}\ndone:\n  {}\n{}{}folder: {} (kept with TRIPLETRAIL_KEEP_TMP=1)",
            self.seed,
            self.seed,
            self.done.join("\n  "),
            self.leader.log(),
            self.follower.log(),
            self.dir.display()
        );
    }

    fn note(&mut self, what: impl Into<String>) {
        self.done.push(what.into());
    }

    fn update(&mut self, text: &str) {
        if let Err(e) = update(&self.leader.base(), text) {
            self.fail(&format!("an update failed: {e}\n{text:.300}"));
        }
    }

    fn start_leader(&mut self) {
        self.leader.start();
        self.proxy.leader.store(self.leader.port, Ordering::SeqCst);
        self.tasks.clear();
        self.leader.wait_ready();
    }

    fn start_follower(&mut self) {
        if self.follower.running.is_none() {
            self.note("start the follower");
            self.follower.start();
        }
    }

    /// One random thing, at times with a cut that falls in it or after it.
    fn step(&mut self) {
        if self.rng.chance(35) {
            // Anywhere from the head of an answer to well into a base.
            let most = [300, 20_000, 2_000_000][self.rng.below(3)];
            let after = self.rng.between(1, most);
            let long = self.rng.millis(100, 1500);
            self.note(format!("cut after {after} bytes, for {long:?}"));
            self.proxy.cut_after(after, long);
        }
        match self.rng.below(100) {
            0..=52 => {
                let n = self.rng.between(1, 40);
                for _ in 0..n {
                    let verb = ["INSERT", "INSERT", "DELETE"][self.rng.below(3)];
                    let quads: String = (0..self.rng.between(1, 6))
                        .map(|_| quad(&mut self.rng))
                        .collect();
                    self.update(&format!("{verb} DATA {{ {quads} }}"));
                }
                self.note(format!("{n} small updates"));
            }
            53..=67 => {
                let n = self.rng.between(500, 20_000);
                let text = long_insert(&mut self.rng, n);
                self.note(format!("insert {n} quads"));
                if self.rng.chance(25) {
                    self.kill_leader_during(text);
                } else {
                    self.update(&text);
                }
            }
            68..=72 => {
                let g = graph(&mut self.rng);
                self.note(format!("delete part of {g}"));
                self.update(&format!(
                    "DELETE {{ GRAPH {g} {{ ?s ?p ?o }} }} INSERT {{ ?s <http://example.com/was> ?o }}
                     WHERE {{ GRAPH {g} {{ ?s ?p ?o FILTER(isNumeric(?o) && ?o < 20) }} }}"
                ));
            }
            73..=83 => {
                let (a, b) = (graph(&mut self.rng), graph(&mut self.rng));
                let text = match self.rng.below(4) {
                    0 => format!("COPY SILENT {a} TO {b}"),
                    1 => format!("MOVE SILENT {a} TO {b}"),
                    2 => format!("ADD SILENT {a} TO {b}"),
                    _ => format!("DROP SILENT GRAPH {a}"),
                };
                self.note(text.clone());
                self.update(&text);
            }
            84..=86 => self.load(),
            87..=91 => {
                self.note("compact the leader");
                let r = request("POST", &format!("{}/$/compact/ds", self.leader.base())).call();
                match r {
                    Ok(r) => {
                        let id = json(r)["taskId"].as_str().unwrap().to_owned();
                        self.tasks.push(id);
                    }
                    Err(e) => self.fail(&format!("no compaction: {e}")),
                }
            }
            92..=95 => {
                let kill = self.rng.chance(60);
                self.note(format!("restart the leader, kill -9: {kill}"));
                self.leader.stop(kill);
                self.start_leader();
            }
            _ => {
                let kill = self.rng.chance(60);
                self.note(format!("stop the follower, kill -9: {kill}"));
                self.follower.stop(kill);
                if self.rng.chance(60) {
                    self.start_follower();
                }
            }
        }
        if self.rng.chance(30) {
            std::thread::sleep(self.rng.millis(1, 150));
        }
    }

    /// Kills the leader while it runs `text`: whether the transaction is in its log after the
    /// restart or not, the replica must agree.
    fn kill_leader_during(&mut self, text: String) {
        let base = self.leader.base();
        let writing = std::thread::spawn(move || update(&base, &text));
        std::thread::sleep(self.rng.millis(1, 800));
        self.leader.stop(true);
        let answered = writing.join().unwrap().is_ok();
        self.note(format!(
            "kill -9 the leader meanwhile, answered: {answered}"
        ));
        self.start_leader();
    }

    /// Loads more quads than the log takes, some of them there already.
    fn load(&mut self) {
        let n = BULK + self.rng.between(1, 5_000);
        if self.rng.chance(50) {
            // In the base that the replica copies for it (#1603).
            let (after, long) = (self.rng.between(1, 3_000_000), self.rng.millis(100, 1500));
            self.note(format!("cut after {after} bytes, for {long:?}"));
            self.proxy.cut_after(after, long);
        }
        let first = self.rng.below(3) * 60_000;
        self.note(format!("load {n} quads from {first}"));
        let mut text = String::new();
        for i in first..first + n {
            let end = if i % 3 == 0 {
                "<http://example.com/g1> ."
            } else {
                "."
            };
            if i % 50 == 0 {
                writeln!(
                    text,
                    "<http://example.com/l{i}> <http://www.opengis.net/ont/geosparql#asWKT> \"POINT({}.5 {}.{})\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .",
                    i % 10,
                    i / 50 % 10,
                    i % 7
                )
            } else {
                writeln!(text, "<http://example.com/l{i}> <http://example.com/n> \"{}\" {end}", i % 977)
            }
            .unwrap();
        }
        let r = request("POST", &format!("{}/ds/data", self.leader.base()))
            .set("Content-Type", "application/n-quads")
            .send_string(&text);
        if let Err(e) = r {
            self.fail(&format!("the load failed: {e}"));
        }
    }

    /// Looks at what the replica says of itself for `long`, while the leader takes no writes:
    /// when it says it is caught up, it must be at the end of the leader's log.
    fn check_says(&mut self, long: Duration) {
        let deadline = Instant::now() + long;
        while Instant::now() < deadline {
            let end = position(&self.leader.base());
            let since = millis();
            // The first answer of the leader since may have been under way before; the one
            // after it was asked for later.
            let (mut first, mut said) = (None, Value::Null);
            while Instant::now() < deadline {
                said = replica(&self.follower.base());
                let contact = said["lastContact"].as_u64().filter(|t| *t > since);
                match (first, contact) {
                    (None, Some(t)) => first = Some(t),
                    (Some(f), Some(t)) if t > f && says_caught_up(&said) => break,
                    _ => {}
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let later = said["lastContact"].as_u64();
            if !(first.is_some() && later > first && says_caught_up(&said)) {
                return;
            }
            let at = (
                said["timeline"].as_str().unwrap_or_default().to_owned(),
                said["generation"].as_u64().unwrap_or_default(),
                said["offset"].as_u64().unwrap_or_default(),
            );
            // A compaction may have moved the leader on to its next log meanwhile.
            if at != end && position(&self.leader.base()) == end {
                self.fail(&format!(
                    "the replica says it is caught up at {at:?}, the leader is at {end:?}: {said}"
                ));
            }
        }
    }

    /// Runs `text`, a transaction of up to gigabytes, which the replica must read from the log.
    fn very_long(&mut self, what: &str, text: &str) {
        let started = Instant::now();
        let bases = replica(&self.follower.base())["bases"].clone();
        self.note(what);
        self.update(text);
        let wrote = started.elapsed();
        let log = std::fs::read_dir(self.dir.join("leader/ds"))
            .unwrap()
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().starts_with("wal-"))
            .map(|f| f.metadata().map_or(0, |m| m.len()))
            .max();
        self.settle(Duration::from_secs(1800));
        if replica(&self.follower.base())["bases"] != bases {
            self.fail("the replica copied a base rather than read the transaction");
        }
        eprintln!(
            "{what}: largest log {} MiB, {wrote:.0?} on the leader, equal after {:.0?}",
            log.unwrap_or_default() >> 20,
            started.elapsed()
        );
    }

    /// No more writes, cuts or stops: the replica must become the leader's equal within
    /// `limit`.
    fn settle(&mut self, limit: Duration) {
        self.note("settle");
        self.proxy.mend();
        self.start_follower();
        let started = Instant::now();
        for id in std::mem::take(&mut self.tasks) {
            let url = format!("{}/$/tasks/{id}", self.leader.base());
            while request("GET", &url)
                .call()
                .is_ok_and(|r| json(r)["finished"].is_null())
            {
                if started.elapsed() > limit {
                    self.fail("the compaction does not end");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let deadline = Instant::now() + limit;
        loop {
            self.check_says(Duration::from_millis(500));
            let (timeline, generation, length) = position(&self.leader.base());
            let r = replica(&self.follower.base());
            if r["timeline"] == timeline.as_str()
                && r["generation"] == generation
                && r["offset"] == length
                && says_caught_up(&r)
            {
                break;
            }
            if Instant::now() > deadline {
                self.fail(&format!(
                    "the replica did not catch up in {limit:?}: the leader is at {timeline}:{generation}:{length}"
                ));
            }
        }
        let (leader, follower) = (self.leader.base(), self.follower.base());
        let (a, b) = (digest(&leader), digest(&follower));
        if a != b {
            let why = format!(
                "the replica differs: {} quads, the leader {}\nmissing on the replica: {}\nonly on the replica: {}",
                b.0,
                a.0,
                missing(&leader, &follower),
                missing(&follower, &leader)
            );
            self.fail(&why);
        }
        if within(&leader) != within(&follower) {
            self.fail("the spatial query gives another answer on the replica");
        }
        self.note(format!("equal: {} quads", a.0));
    }
}

/// One seed: rounds of random steps, the two compared after each.
fn run(seed: u64, very_long: Option<usize>) {
    let started = Instant::now();
    let dir = tripletrail_testdir::tempdir("replica-equality");
    let mut pair = Pair::new(seed, dir.path(), very_long.is_some());
    if let Some(n) = very_long {
        pair.settle(Duration::from_secs(60));
        let text = long_insert(&mut pair.rng, n);
        pair.very_long(&format!("insert {n} quads"), &text);
        pair.very_long("drop them", "DROP NAMED");
    }
    for _ in 0..3 {
        for _ in 0..pair.rng.between(8, 20) {
            pair.step();
            if pair.follower.running.is_some() && pair.rng.chance(20) {
                pair.check_says(Duration::from_millis(100));
            }
        }
        pair.settle(Duration::from_secs(60));
    }
    assert!(pair.proxy.shortened.load(Ordering::SeqCst) > 0);
    eprintln!(
        "seed {seed}: equal after {} steps, {} cuts, {:.0?}",
        pair.done.len(),
        pair.proxy.carrying.lock().unwrap().cuts,
        started.elapsed()
    );
}

#[test]
fn a_replica_ends_with_all_of_its_leaders_data() {
    let number = |name: &str| -> Option<u64> { std::env::var(name).ok()?.parse().ok() };
    // CI's run on Oxigraph's store would only do the same again: a leader has TripleTrail's.
    if std::env::var("TRIPLETRAIL_STORE").is_ok_and(|s| s == "oxigraph") {
        return;
    }
    let very_long = number("REPLICA_EQUALITY_QUADS").map(|n| n as usize);
    if let Some(seed) = number("REPLICA_EQUALITY_SEED") {
        return run(seed, very_long);
    }
    let Some(seconds) = number("REPLICA_EQUALITY_SECONDS") else {
        return SHORT.iter().for_each(|seed| run(*seed, very_long));
    };
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut seed = 1;
    while Instant::now() < deadline {
        run(seed, very_long.filter(|_| seed == 1));
        seed += 1;
    }
}
