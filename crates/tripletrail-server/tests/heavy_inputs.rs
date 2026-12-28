//! Every function, aggregate and service function keeps to the limits of the query that calls
//! it, whoever adds it: the names come from the library's own lists, and one without an input here
//! that makes it work fails the test. The same for the server's endpoints and formats. Only
//! SPARQL's own seven aggregates are written out here.
//!
//! Servers of their own process, with `--query-memory` and `--timeout`, are sent an input that is
//! large for each function. For each request:
//!
//! - an answer comes within the timeout and [`struct@GRACE`];
//! - the process grows by at most [`MOST_MB`];
//! - afterwards it does nothing more, and it still runs;
//! - and when the timeout or the memory stopped it: asked again by a client that leaves, the
//!   server stops working on it soon, and answers another caller at once.
//!
//! `cargo test --release -p tripletrail-server --test heavy_inputs -- --ignored --nocapture` asks
//! everything, in about half an hour. Without `--ignored`, a few of each kind are asked; that a
//! plain function has an input that makes it work shows only when everything is.
//!
//! - `HEAVY_ONLY=text` asks only what has `text` in its name (several, with commas between).
//! - `HEAVY_SERVERS=n` runs `n` servers side by side (half the processors otherwise).
//! - `HEAVY_LOG=1` prints how each request ended.
//! - `HEAVY_EXE=path` runs that `tripletrail` rather than the one built here.
#![cfg(target_os = "linux")]

#[path = "support/listening.rs"]
mod listening;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(2);
/// How long after the timeout an answer may still come, and how long after an answer, or after its
/// client left, the server may still work. Longer for a debug build, which looks at the timeout as
/// often and takes longer in between.
static GRACE: LazyLock<Duration> = LazyLock::new(|| {
    let debug = cfg!(debug_assertions) && std::env::var_os("HEAVY_EXE").is_none();
    Duration::from_secs(if debug { 8 } else { 2 })
});
const MEMORY_MB: u64 = 200;
/// How much the process may grow. More than the query memory, which counts what a query keeps, at
/// its size: the process also has the request, the answer on its way out, collections that
/// were just copied to twice their size, and freed memory that the allocator hasn't given back.
/// What isn't counted at all grows far past this with the inputs here.
const MOST_MB: u64 = 4 * MEMORY_MB + 100;
/// Past this the server is killed, before the machine runs out.
const KILL_MB: u64 = 3000;

const PREFIXES: &str = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st: <http://w3id.org/tripletrail/st#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
PREFIX path: <http://w3id.org/tripletrail/path#>
PREFIX win: <http://w3id.org/tripletrail/window#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
";

// ---- The server, and what it is asked.

/// A request, and what it is an input for: `kind name`, such as `function st:ST_Buffer`.
struct Probe {
    entry: String,
    /// What the input is, for the messages.
    input: String,
    /// The result columns to try in the place of `⟦⟧`, until the function has one.
    columns: &'static [&'static str],
    method: &'static str,
    /// `WORKSPACE` in it is the id of the server's workspace.
    path: String,
    content_type: &'static str,
    /// What is asked, in which `⟦L1⟧` stands for the value of that name in [`static@LITERALS`].
    body: String,
}

impl Probe {
    /// A query over the dataset, whose result is one number: more than 0 when it has a value.
    fn query(entry: String, input: String, query: &str) -> Self {
        Self {
            entry,
            input,
            columns: &[],
            method: "POST",
            path: "/ds/query".to_owned(),
            content_type: "application/sparql-query",
            body: format!("{PREFIXES}{query}"),
        }
    }

    /// Whether its answer is a number of [`Self::query`].
    fn counts(&self) -> bool {
        self.entry.split(' ').next() != Some("route")
    }

    fn body(&self, column: &str) -> String {
        let mut parts = self.body.split('⟦');
        let mut query = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            let (name, rest) = part.split_once('⟧').expect("closed");
            query += if name.is_empty() {
                column
            } else {
                &LITERALS[name]
            };
            query += rest;
        }
        query
    }

    /// Asks it of `server`, and when a limit stopped it, again by a client that leaves.
    fn ask(&self, server: &mut Heavy, leaving: bool) -> Result<(Ended, String), String> {
        let mut column = self.columns.first().copied().unwrap_or_default().to_owned();
        let mut others = self.columns.iter().skip(1);
        loop {
            let body = self.body(&column);
            let (ended, said) = server.ask(self, &body)?;
            if ended == Ended::Nothing && said.contains("result column") {
                // The message lists the columns, or names the function's one.
                let listed = said
                    .split_once("(it has ")
                    .and_then(|(_, l)| l.split([',', ')']).next());
                let next = listed
                    .filter(|l| *l != column)
                    .or_else(|| others.next().copied());
                if let Some(next) = next {
                    column = next.to_owned();
                    continue;
                }
            }
            if ended == Ended::Stopped && leaving {
                server.leave(self, &body)?;
            }
            return Ok((ended, said));
        }
    }
}

/// How a request ended, when the limits were kept to.
#[derive(Clone, Copy, PartialEq)]
enum Ended {
    /// With an answer that has a value.
    Value,
    /// The timeout, the memory or another limit stopped it.
    Stopped,
    /// Without a value: the input was not one the function takes.
    Nothing,
}

struct Heavy {
    started: listening::Listening,
    workspace: String,
    _place: tripletrail_testdir::TestDir,
}

impl Drop for Heavy {
    fn drop(&mut self) {
        let _ = self.started.child.kill();
        let _ = self.started.child.wait();
    }
}

impl Heavy {
    fn start(data: &Path) -> Self {
        let exe = std::env::var("HEAVY_EXE")
            .unwrap_or_else(|_| env!("CARGO_BIN_EXE_tripletrail").to_owned());
        let place = tripletrail_testdir::tempdir("heavy-store");
        let started = listening::spawn(
            Command::new(exe)
                .args(["serve", "--bind", "127.0.0.1:0", "--dataset", "ds"])
                .args(["--query-memory", &format!("{MEMORY_MB}M")])
                .args(["--timeout", &TIMEOUT.as_secs().to_string()])
                .args(["--threads", "8", "--mcp", "--location"])
                .arg(place.path())
                .arg("--load")
                .arg(data)
                .env_remove("TRIPLETRAIL_STORE")
                .stdout(Stdio::null()),
        );
        let mut heavy = Self {
            started,
            workspace: String::new(),
            _place: place,
        };
        let from = Instant::now();
        while heavy.get("/$/ready", Duration::from_secs(5)).0 != 200 {
            assert!(from.elapsed() < Duration::from_secs(120), "never ready");
            std::thread::sleep(Duration::from_millis(50));
        }
        let made = ureq::post(&format!("{}/$/workspaces", heavy.started.base()))
            .set("Content-Type", "application/json")
            .send_string(&workspace())
            .unwrap();
        let made: serde_json::Value = serde_json::from_str(&made.into_string().unwrap()).unwrap();
        heavy.workspace = made["id"].as_str().unwrap().to_owned();
        heavy
    }

    /// The processor time it has used, in hundredths of a second.
    fn ticks(&self) -> u64 {
        std::fs::read_to_string(format!("/proc/{}/stat", self.started.child.id()))
            .ok()
            .and_then(|s| {
                let fields: Vec<&str> = s.rsplit_once(')')?.1.split_whitespace().collect();
                Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
            })
            .unwrap_or(0)
    }

    fn runs(&mut self) -> bool {
        matches!(self.started.child.try_wait(), Ok(None))
    }

    /// Whether it does nothing within [`struct@GRACE`].
    fn idles(&self) -> bool {
        let from = Instant::now();
        loop {
            let before = self.ticks();
            std::thread::sleep(Duration::from_millis(200));
            if self.ticks() - before < 5 {
                return true;
            }
            if from.elapsed() > *GRACE {
                return false;
            }
        }
    }

    fn connect(&self, wait: Duration) -> std::io::Result<TcpStream> {
        let stream = TcpStream::connect(("127.0.0.1", self.started.port))?;
        stream.set_read_timeout(Some(wait))?;
        stream.set_write_timeout(Some(wait))?;
        Ok(stream)
    }

    fn get(&self, path: &str, wait: Duration) -> (u16, String) {
        let asked = self.connect(wait).and_then(|mut s| {
            write!(
                s,
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            )?;
            answer(&mut s)
        });
        asked.unwrap_or_else(|e| (0, e.to_string()))
    }

    fn send(&self, probe: &Probe, body: &str, wait: Duration) -> std::io::Result<TcpStream> {
        let mut stream = self.connect(wait)?;
        let accept = if probe.counts() { "text/csv" } else { "*/*" };
        write!(
            stream,
            "{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nAccept: {accept}\r\n\
             Content-Type: {}\r\nContent-Length: {}\r\n\r\n",
            probe.method,
            probe.path.replace("WORKSPACE", &self.workspace),
            probe.content_type,
            body.len()
        )?;
        // A body that is refused before its end is not read: the answer says why.
        let _ = stream.write_all(body.as_bytes());
        Ok(stream)
    }

    /// Asks `probe` with `body`: how it ended, or what limit it passed. A task that runs one at
    /// a time, such as a digest, may still have the one of the request before: then it asks
    /// again, for a minute at most.
    fn ask(&mut self, probe: &Probe, body: &str) -> Result<(Ended, String), String> {
        let asked = Instant::now();
        loop {
            let ended = self.ask_once(probe, body)?;
            let busy = ended.1.starts_with("409") && ended.1.contains("already running");
            if !busy || asked.elapsed() > Duration::from_secs(60) {
                return Ok(ended);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn ask_once(&mut self, probe: &Probe, body: &str) -> Result<(Ended, String), String> {
        let id = self.started.child.id();
        let base = resident_mb(id);
        let (done, most) = (AtomicBool::new(false), AtomicU64::new(base));
        let asked = Instant::now();
        let got = std::thread::scope(|scope| {
            let (done, most) = (&done, &most);
            scope.spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    let now = resident_mb(id);
                    most.fetch_max(now, Ordering::Relaxed);
                    if now > KILL_MB {
                        let _ = Command::new("kill").args(["-9", &id.to_string()]).status();
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            let got = self
                .send(probe, body, TIMEOUT + *GRACE)
                .and_then(|mut s| answer(&mut s));
            done.store(true, Ordering::Relaxed);
            got
        });
        let took = asked.elapsed();
        let more = most.into_inner().saturating_sub(base);
        if !self.runs() {
            return Err(format!("the server ended ({more} MB more, {took:.1?})"));
        }
        if took > TIMEOUT + *GRACE {
            return Err(format!("no answer after {took:.1?}"));
        }
        if more > MOST_MB {
            return Err(format!("the server grew by {more} MB"));
        }
        let (status, text) = got.map_err(|e| format!("no answer: {e}"))?;
        // A short answer leaves nothing behind that takes long.
        if took > TIMEOUT / 4 && !self.idles() {
            return Err(format!(
                "still at work after its answer ({status}, {took:.1?})"
            ));
        }
        let value = !probe.counts()
            || text
                .lines()
                .nth(1)
                .is_some_and(|l| !matches!(l.trim(), "" | "0"));
        let ended = match status {
            200..=399 if value => Ended::Value,
            200..=399 => Ended::Nothing,
            400 if text.contains("more than")
                || text.contains("of at most")
                || text.contains("too many") =>
            {
                Ended::Stopped
            }
            503 | 413 | 422 | 431 => Ended::Stopped,
            400..=499 => Ended::Nothing,
            _ => return Err(format!("status {status}: {text}")),
        };
        Ok((
            ended,
            format!("{status} {}", text.trim().replace('\n', " | ")),
        ))
    }

    /// Asks `probe` and leaves while the server is at it.
    fn leave(&mut self, probe: &Probe, body: &str) -> Result<(), String> {
        let stream = self
            .send(probe, body, TIMEOUT + *GRACE)
            .map_err(|e| format!("not sent: {e}"))?;
        std::thread::sleep(TIMEOUT / 10);
        let _ = stream.shutdown(Shutdown::Both);
        drop(stream);
        let left = Instant::now();
        let (status, text) = self.get("/ds/query?query=ASK%7B%7D", *GRACE);
        if status != 200 {
            return Err(format!(
                "another caller gets no answer once its client left: {status} {text}"
            ));
        }
        // Before the timeout would have stopped it.
        if !self.idles() {
            return Err(format!(
                "still at work {:.1?} after its client left",
                left.elapsed()
            ));
        }
        Ok(())
    }
}

/// The memory of the process `id`.
fn resident_mb(id: u32) -> u64 {
    std::fs::read_to_string(format!("/proc/{id}/status"))
        .ok()
        .and_then(|s| {
            let line = s.lines().find(|l| l.starts_with("VmRSS"))?;
            line.split_whitespace().nth(1)?.parse::<u64>().ok()
        })
        .unwrap_or(0)
        / 1024
}

/// The status of an answer, and the start of its body. An answer that was cut off has the status
/// 503: the limit that stopped it came after its first rows.
fn answer(stream: &mut TcpStream) -> std::io::Result<(u16, String)> {
    let (mut all, mut last) = (Vec::new(), Vec::new());
    let mut part = vec![0; 1 << 16];
    loop {
        let n = stream.read(&mut part)?;
        if n == 0 {
            break;
        }
        if all.len() < 4096 {
            all.extend_from_slice(&part[..n]);
        }
        last.extend_from_slice(&part[n.saturating_sub(5)..n]);
        last.drain(..last.len().saturating_sub(5));
    }
    let text = String::from_utf8_lossy(&all).into_owned();
    let (head, mut rest) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok());
    let status = status.ok_or_else(|| std::io::Error::other("no answer"))?;
    if !head.to_lowercase().contains("transfer-encoding: chunked") {
        return Ok((status, rest.chars().take(300).collect()));
    }
    let mut body = String::new();
    while let Some((size, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size, 16).unwrap_or(0);
        body.extend(after.get(..size).unwrap_or(after).chars().take(300));
        rest = after.get(size + 2..).unwrap_or_default();
    }
    let whole = last.ends_with(b"0\r\n\r\n");
    Ok((if whole { status } else { 503 }, body))
}

/// Asks `probes`, some servers side by side, and says what passed a limit and which entries had
/// no input that made them work.
fn run(probes: Vec<Probe>, everything: bool) {
    let dir = tripletrail_testdir::tempdir("heavy-inputs");
    let data = dir.join("data.nq");
    std::fs::write(&data, triples()).unwrap();
    let only = std::env::var("HEAVY_ONLY").ok();
    let probes: Vec<Probe> = probes
        .into_iter()
        .filter(|p| {
            only.as_ref()
                .is_none_or(|o| o.split(',').any(|o| p.entry.contains(o)))
        })
        .collect();
    let servers = std::env::var("HEAVY_SERVERS")
        .ok()
        .and_then(|n| n.parse().ok());
    let servers = servers
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2)));
    let log = std::env::var_os("HEAVY_LOG").is_some();
    let next = AtomicUsize::new(0);
    let findings = Mutex::new(Vec::new());
    let entries: Mutex<BTreeMap<&str, (bool, String)>> = Mutex::default();
    std::thread::scope(|scope| {
        for _ in 0..servers {
            scope.spawn(|| {
                let mut server = Heavy::start(&data);
                while let Some(p) = probes.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let mut result = p.ask(&mut server, everything);
                    // One asked beside another may be late for want of a processor: once more.
                    if result.is_err() {
                        server = Heavy::start(&data);
                        result = p.ask(&mut server, everything);
                    }
                    if let (true, Ok((_, said))) = (log, &result) {
                        println!("{} ({}): {}", p.entry, p.input, said);
                    }
                    let mut entries = entries.lock().unwrap();
                    let entry = entries.entry(&p.entry).or_default();
                    match result {
                        Ok((ended, said)) => {
                            entry.0 |= ended != Ended::Nothing;
                            entry.1 = format!("{}: {said}", p.input);
                        }
                        Err(what) => {
                            drop(entries);
                            println!("{} ({}): {what}", p.entry, p.input);
                            let mut findings = findings.lock().unwrap();
                            findings.push(format!("{} ({}): {what}", p.entry, p.input));
                            server = Heavy::start(&data);
                        }
                    }
                }
            });
        }
    });
    let mut findings = findings.into_inner().unwrap();
    let found: BTreeSet<String> = findings
        .iter()
        .map(|f| f.split(" (").next().unwrap().to_owned())
        .collect();
    for (entry, (works, said)) in entries.into_inner().unwrap() {
        let none = NO_INPUT
            .iter()
            .any(|(route, _)| entry.strip_prefix("route ") == Some(route));
        if !works && !none && !found.contains(entry) {
            findings.push(format!(
                "{entry} has no input here that makes it work: give it one. The last: {}",
                said
            ));
        }
    }
    assert!(
        findings.is_empty(),
        "{} findings:\n{}",
        findings.len(),
        findings.join("\n")
    );
}

// ---- The data and the literals.

/// Points of a repeatable spread in the square of `size`.
fn spread(n: usize, size: f64) -> Vec<(f64, f64)> {
    let mut x: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % 1_000_000) as f64 / 1e6 * size
    };
    (0..n).map(|_| (next(), next())).collect()
}

/// The side of the grid of roads, `<urn:v{i}_{j}>`.
const SIDE: usize = 60;
const ROWS: usize = 20_000;

fn triples() -> String {
    let mut out = String::new();
    const WKT: &str = "<http://www.opengis.net/ont/geosparql#wktLiteral>";
    const INTEGER: &str = "<http://www.w3.org/2001/XMLSchema#integer>";
    for i in 0..SIDE {
        for j in 0..SIDE {
            let (x, y) = (5.0 + j as f64 / 1e3, 50.0 + i as f64 / 1e3);
            writeln!(
                out,
                "<urn:v{i}_{j}> <urn:geom> \"POINT({x:.4} {y:.4})\"^^{WKT} ."
            )
            .unwrap();
            for (a, b) in [(i + 1, j), (i, j + 1)] {
                if a < SIDE && b < SIDE {
                    let e = format!("<urn:e{i}_{j}_{a}_{b}>");
                    writeln!(
                        out,
                        "{e} <urn:from> <urn:v{i}_{j}> .\n{e} <urn:to> <urn:v{a}_{b}> .\n\
                         {e} <urn:len> \"1\"^^{INTEGER} ."
                    )
                    .unwrap();
                }
            }
        }
    }
    for i in 0..ROWS {
        let (n, m) = ((i * 7 + 1) % ROWS, (i * 3 + 5) % ROWS);
        writeln!(
            out,
            "<urn:b{i}> <urn:val> \"{i}\"^^{INTEGER} .\n<urn:b{i}> <urn:grp> <urn:g{}> .\n\
             <urn:b{i}> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <urn:Thing> .\n\
             <urn:b{i}> <urn:next> <urn:b{n}> .\n<urn:b{i}> <urn:next> <urn:b{m}> .",
            i % 50
        )
        .unwrap();
    }
    out + COMPATIBILITY
}

/// A vehicle, a rule that asks every road for what the roads after it have, all the way through the
/// network, and a rule that makes a triple of every two rows.
const COMPATIBILITY: &str = r#"<urn:truck> <urn:weight> "30"^^<http://www.w3.org/2001/XMLSchema#integer> .
<urn:rule> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://w3id.org/tripletrail/compat#Rule> <urn:rules> .
<urn:rule> <http://w3id.org/tripletrail/compat#vehiclePath> <urn:weight> <urn:rules> .
<urn:rule> <http://w3id.org/tripletrail/compat#constraint> <http://www.w3.org/ns/shacl#minInclusive> <urn:rules> .
<urn:rule> <http://w3id.org/tripletrail/compat#edgePath> _:l1 <urn:rules> .
_:l1 <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> <urn:to> <urn:rules> .
_:l1 <http://www.w3.org/1999/02/22-rdf-syntax-ns#rest> _:l2 <urn:rules> .
_:l2 <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> _:more <urn:rules> .
_:l2 <http://www.w3.org/1999/02/22-rdf-syntax-ns#rest> _:l3 <urn:rules> .
_:l3 <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> _:back <urn:rules> .
_:l3 <http://www.w3.org/1999/02/22-rdf-syntax-ns#rest> _:l4 <urn:rules> .
_:l4 <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> <urn:len> <urn:rules> .
_:l4 <http://www.w3.org/1999/02/22-rdf-syntax-ns#rest> <http://www.w3.org/1999/02/22-rdf-syntax-ns#nil> <urn:rules> .
_:back <http://www.w3.org/ns/shacl#inversePath> <urn:from> <urn:rules> .
_:more <http://www.w3.org/ns/shacl#zeroOrMorePath> _:s1 <urn:rules> .
_:s1 <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> _:back <urn:rules> .
_:s1 <http://www.w3.org/1999/02/22-rdf-syntax-ns#rest> _:s2 <urn:rules> .
_:s2 <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> <urn:to> <urn:rules> .
_:s2 <http://www.w3.org/1999/02/22-rdf-syntax-ns#rest> <http://www.w3.org/1999/02/22-rdf-syntax-ns#nil> <urn:rules> .
<urn:shape> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://www.w3.org/ns/shacl#NodeShape> <urn:shapes> .
<urn:shape> <http://www.w3.org/ns/shacl#targetSubjectsOf> <urn:val> <urn:shapes> .
<urn:shape> <http://www.w3.org/ns/shacl#rule> _:r <urn:shapes> .
_:r <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://www.w3.org/ns/shacl#SPARQLRule> <urn:shapes> .
<urn:check> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://www.w3.org/ns/shacl#NodeShape> <urn:checks> .
<urn:check> <http://www.w3.org/ns/shacl#targetSubjectsOf> <urn:val> <urn:checks> .
<urn:check> <http://www.w3.org/ns/shacl#sparql> _:c <urn:checks> .
_:c <http://www.w3.org/ns/shacl#select> "SELECT $this ?value { $this <urn:val> ?x . ?b <urn:val> ?value }" <urn:checks> .
_:r <http://www.w3.org/ns/shacl#construct> "CONSTRUCT { $this <urn:z> ?y } { ?b <urn:val> ?y }" <urn:shapes> .
"#;

/// A comb of `n` teeth, turned by a quarter when `turned`.
fn comb(n: usize, area: bool, turned: bool) -> String {
    let mut points = Vec::new();
    for i in 0..n {
        let (x, top) = (i as f64, n as f64);
        if area {
            points.extend([(x, 0.0), (x, top), (x + 0.5, top), (x + 0.5, 0.0)]);
        } else {
            points.extend([(x, 0.0), (x + 0.5, top)]);
        }
    }
    if area {
        points.extend([(n as f64, -1.0), (0.0, -1.0), (0.0, 0.0)]);
    }
    let points: Vec<String> = points
        .into_iter()
        .map(|(x, y)| {
            if turned {
                (y + 0.01, x + 0.013)
            } else {
                (x, y)
            }
        })
        .map(|(x, y)| format!("{:.6} {:.6}", x / 1e3, y / 1e3))
        .collect();
    points.join(", ")
}

fn joined<T>(items: &[T], each: impl Fn(&T) -> String) -> String {
    items.iter().map(each).collect::<Vec<_>>().join(", ")
}

/// Large values by name, as SPARQL.
static LITERALS: LazyLock<BTreeMap<&str, String>> = LazyLock::new(|| {
    let mut all = literals();
    all.extend(bodies());
    all
});

fn literals() -> BTreeMap<&'static str, String> {
    let wkt = |s: String| format!("\"{s}\"^^geo:wktLiteral");
    let text = |s: String| format!("\"{s}\"");
    let points = spread(60_000, 5.0);
    let multi = |points: &[(f64, f64)]| {
        format!(
            "MULTIPOINT({})",
            joined(points, |(x, y)| format!("({x:.5} {y:.5})"))
        )
    };
    let line = joined(&points[..20_000], |(x, y)| format!("{x:.5} {y:.5}"));
    let pairs = |open: &str, close: &str, between: &str, n: usize| {
        let of = |(x, y): &(f64, f64)| format!("{open}{x:.5}{between}{y:.5}{close}");
        points[..n].iter().map(of).collect::<Vec<_>>()
    };
    let json = pairs("[", "]", ",", 40_000).join(",");
    let gml = pairs("", "", " ", 40_000).join(" ");
    let kml = pairs("", "", ",", 40_000).join(" ");
    let mut wkb = String::from("0102000000");
    let hex = |out: &mut String, bytes: &[u8]| {
        for b in bytes {
            write!(out, "{b:02X}").unwrap();
        }
    };
    hex(&mut wkb, &40_000u32.to_le_bytes());
    for (x, y) in &points[..40_000] {
        hex(&mut wkb, &x.to_le_bytes());
        hex(&mut wkb, &y.to_le_bytes());
    }
    // One line with a delta of (1, 1) for each of 50,000 points.
    let twkb = format!("0200D08603{}", "0202".repeat(50_000));
    let vector = |v: &str| format!("\"[{}]\"^^tt:vector", vec![v; 200_000].join(","));
    BTreeMap::from([
        ("L1", wkt(format!("LINESTRING({})", comb(4000, false, false)))),
        ("L2", wkt(format!("LINESTRING({})", comb(4000, false, true)))),
        ("P1", wkt(format!("POLYGON(({}))", comb(1500, true, false)))),
        ("P2", wkt(format!("POLYGON(({}))", comb(1500, true, true)))),
        ("M1", wkt(multi(&points))),
        ("M2", wkt(multi(&points[..30_000]))),
        (
            "C1",
            wkt(format!(
                "MULTIPOLYGON({})",
                joined(&points[..4000], |(x, y)| {
                    let (a, b) = (x + 1.0, y + 1.0);
                    format!("(({x:.4} {y:.4},{a:.4} {y:.4},{a:.4} {b:.4},{x:.4} {b:.4},{x:.4} {y:.4}))")
                })
            )),
        ),
        (
            "K1",
            wkt(format!(
                "MULTILINESTRING({})",
                joined(&points[..6000], |(x, y)| format!("({x:.4} {y:.4},{:.4} {x:.4})", 5.0 - y))
            )),
        ),
        ("H1", wkt(format!("LINESTRING({line})"))),
        (
            "Z1",
            wkt(format!(
                "LINESTRING ZM({})",
                points[..20_000]
                    .iter()
                    .enumerate()
                    .map(|(i, (x, y))| format!("{x:.5} {y:.5} {x:.3} {i}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        ),
        (
            "wktlines",
            text(format!(
                "MULTILINESTRING({})",
                joined(&points[..6000], |(x, y)| format!("({x:.4} {y:.4},{:.4} {x:.4})", 5.0 - y))
            )),
        ),
        ("collection", text(format!("GEOMETRYCOLLECTION({})", joined(&points, |(x, y)| format!("POINT({x:.4} {y:.4})"))))),
        (
            "holes",
            wkt(format!(
                "POLYGON((-1 -1,60000 -1,60000 2,-1 2,-1 -1),{})",
                joined(&(0..20_000).collect::<Vec<_>>(), |i| {
                    let (a, b) = (2 * i, 2 * i + 1);
                    format!("({a} 0,{a} 1,{b} 1,{b} 0,{a} 0)")
                })
            )),
        ),
        ("ring", wkt(format!("LINESTRING({})", comb(1500, true, false)))),
        ("square", wkt("LINESTRING(0 0,1 0,1 1,0 1,0 0)".to_owned())),
        ("polyline", text("~hsF~hsF".repeat(50_000))),
        (
            "marc",
            format!(
                "'<record xmlns=\"http://www.loc.gov/MARC21/slim\">{}</record>'",
                "<datafield tag=\"034\" ind1=\"1\" ind2=\" \"><subfield code=\"d\">E0010000</subfield>\
                 <subfield code=\"e\">E0020000</subfield><subfield code=\"f\">N0020000</subfield>\
                 <subfield code=\"g\">N0010000</subfield></datafield>"
                    .repeat(20_000)
            ),
        ),
        (
            "cube",
            wkt("POLYHEDRALSURFACE Z(((0 0 0,0 1 0,1 1 0,1 0 0,0 0 0)),((0 0 1,1 0 1,1 1 1,0 1 1,0 0 1)),\
                 ((0 0 0,1 0 0,1 0 1,0 0 1,0 0 0)),((0 1 0,0 1 1,1 1 1,1 1 0,0 1 0)),\
                 ((0 0 0,0 0 1,0 1 1,0 1 0,0 0 0)),((1 0 0,1 1 0,1 1 1,1 0 1,1 0 0)))".to_owned()),
        ),
        (
            "patches",
            wkt(format!(
                "POLYHEDRALSURFACE Z({})",
                joined(&(0..20_000).collect::<Vec<_>>(), |i| {
                    let j = i + 1;
                    format!("(({i} 0 0,{j} 0 0,{j} 1 0,{i} 1 0,{i} 0 0))")
                })
            )),
        ),
        ("words", text("ab cd ".repeat(100_000))),
        ("words2", text("ba dc ".repeat(100_000))),
        ("wkt", text(format!("LINESTRING({line})"))),
        ("wktpoly", text(format!("POLYGON(({}))", comb(1500, true, false)))),
        ("json", format!("'{{\"type\":\"LineString\",\"coordinates\":[{json}]}}'")),
        (
            "gml",
            format!("'<gml:LineString xmlns:gml=\"http://www.opengis.net/gml\"><gml:posList>{gml}</gml:posList></gml:LineString>'"),
        ),
        ("kml", format!("'<LineString><coordinates>{kml}</coordinates></LineString>'")),
        ("wkb", text(wkb)),
        ("twkb", text(twkb)),
        ("digits", text("9".repeat(300_000))),
        ("kms", text((0..50_000).map(|i| format!("{}:{i}.0", f64::from(i) / 50_000.0)).collect::<Vec<_>>().join(" "))),
        ("small", format!("\"[{}]\"^^tt:vector", vec!["1"; 4000].join(","))),
        ("name", format!("<urn:{}>", "a".repeat(200_000))),
        ("vector", vector("1")),
        ("vector2", vector("0.5")),
    ])
}

const GEOMETRIES: [&str; 7] = ["L1", "P1", "M1", "C1", "K1", "H1", "Z1"];
const GEOMETRY_PAIRS: [(&str, &str); 7] = [
    ("L1", "L2"),
    ("P1", "P2"),
    ("M1", "M2"),
    ("C1", "P1"),
    ("K1", "L1"),
    ("H1", "L2"),
    ("Z1", "Z1"),
];
const TEXTS: [&str; 10] = [
    "words", "wkt", "wktpoly", "json", "gml", "kml", "wkb", "twkb", "digits", "vector",
];
const TEXT_PAIRS: [(&str, &str); 3] = [
    ("words", "words2"),
    ("vector", "vector2"),
    ("digits", "digits"),
];

const NUMBERS: [&str; 5] = ["0.000000001", "0.0001", "1", "1000000", "100000000000"];

/// The arguments tried for a function that takes `n`, a name of [`literals`] being its value.
fn arguments(geometry: bool, n: usize) -> Vec<Vec<String>> {
    let mut all: Vec<Vec<&str>> = Vec::new();
    let (values, pairs): (&[&str], &[(&str, &str)]) = if geometry {
        (&GEOMETRIES, &GEOMETRY_PAIRS)
    } else {
        (&TEXTS, &TEXT_PAIRS)
    };
    if n == 1 {
        all.extend(values.iter().map(|v| vec![*v]));
    }
    if n >= 2 {
        all.extend(pairs.iter().map(|(a, b)| {
            let mut args = vec![*a, *b];
            args.resize(n, "0.0001");
            args
        }));
        let numbers = if geometry {
            &NUMBERS[..]
        } else {
            &NUMBERS[2..4]
        };
        for v in &values[..4] {
            all.extend(numbers.iter().map(|number| {
                let mut args = vec![*v];
                args.resize(n, number);
                args
            }));
        }
    }
    let owned = |args: Vec<&str>| args.into_iter().map(str::to_owned).collect();
    all.into_iter().map(owned).collect()
}

/// Inputs for the functions that [`arguments`] has none for: what they take has a form of its own.
/// A function whose arguments are all of a few bytes has those: a wrong size is then what is heavy.
const OWN_INPUTS: &[(&str, &[&str])] = &[
    (
        "tan sqrt sin log log10 exp exp10 cos atan asin acos abs ceiling floor round round-half-to-even \
      numeric-unary-minus numeric-unary-plus codepoints-to-string cbrt cosh expm1 getExponent log1p \
      nextDown nextUp rint signum sinh tanh toDegrees toRadians ulp",
        &["0.5", "65"],
    ),
    (
        "pow atan2 numeric-add numeric-subtract numeric-multiply numeric-divide numeric-mod \
      numeric-integer-divide numeric-equal numeric-less-than numeric-greater-than copySign floorDiv \
      floorMod hypot IEEEremainder max min mod nextAfter scalb",
        &["2.5 , 100000"],
    ),
    (
        "IEEEremainder scalb",
        &["1e-300 , 2000000000", "1e300 , -2000000000"],
    ),
    ("round-half-to-even", &["2.5 , 1000000"]),
    ("round", &["2.5 , 1000000"]),
    (
        "format-number decimalFormat",
        &["1e300 , '#,##0.00'", "1 , ⟦words⟧"],
    ),
    ("format-integer", &["1000000 , 'w'", "1 , ⟦words⟧"]),
    ("matches", &["words , '(a|b|ab)*c'", "words , words2"]),
    (
        "replace",
        &["words , 'a' , words2", "words , '(a|b|ab)*c' , '$1$1$1'"],
    ),
    ("tokenize", &["words , ' '"]),
    ("translate", &["words , words2 , words"]),
    (
        "years-from-dateTime year-from-dateTime months-from-dateTime month-from-dateTime \
      days-from-dateTime day-from-dateTime hours-from-dateTime minutes-from-dateTime \
      seconds-from-dateTime timezone-from-dateTime adjust-dateTime-to-timezone",
        &["NOW()"],
    ),
    (
        "years-from-date year-from-date months-from-date month-from-date days-from-date day-from-date \
      timezone-from-date adjust-date-to-timezone",
        &["'2020-02-03Z'^^xsd:date"],
    ),
    (
        "hours-from-time minutes-from-time seconds-from-time timezone-from-time \
      adjust-time-to-timezone",
        &["'10:11:12Z'^^xsd:time"],
    ),
    (
        "years-from-duration months-from-duration days-from-duration hours-from-duration \
      minutes-from-duration seconds-from-duration millis-from-duration",
        &["'P1Y2M3DT4H5M6S'^^xsd:duration"],
    ),
    (
        "asWeeks asDays asHours asMinutes asSeconds asMillis",
        &["'P30DT4H5M6S'^^xsd:duration"],
    ),
    ("timeMillis", &["NOW()"]),
    (
        "cast",
        &[
            "words , xsd:string",
            "digits , xsd:integer",
            "words , <urn:t>",
        ],
    ),
    (
        "dateTime",
        &["'2020-02-03Z'^^xsd:date , '10:11:12Z'^^xsd:time"],
    ),
    (
        "format-dateTime",
        &["NOW() , '[Y0001]-[M01]'", "NOW() , ⟦words⟧"],
    ),
    (
        "format-date",
        &[
            "'2020-02-03Z'^^xsd:date , '[Y0001]'",
            "'2020-02-03Z'^^xsd:date , ⟦words⟧",
        ],
    ),
    (
        "format-time",
        &[
            "'10:11:12Z'^^xsd:time , '[H01]'",
            "'10:11:12Z'^^xsd:time , ⟦words⟧",
        ],
    ),
    (
        "tt:period tt:yearsBetween",
        &["'2020-02-03T00:00:00Z'^^xsd:dateTime , NOW()"],
    ),
    (
        "yearsBetween monthsBetween daysBetween weeksBetween hoursBetween minutesBetween \
      secondsBetween millisBetween",
        &["'2020-02-03T00:00:00Z'^^xsd:dateTime , NOW()"],
    ),
    ("tt:periodStart tt:periodEnd tt:periodDuration", &["PERIOD"]),
    (
        "tt:periodAfter tt:periodBefore tt:periodContains tt:periodDuring tt:periodEquals \
      tt:periodFinishedBy tt:periodFinishes tt:periodIntersects tt:periodMeets tt:periodMetBy \
      tt:periodOverlappedBy tt:periodOverlaps tt:periodStartedBy tt:periodStarts \
      tt:periodStrictlyContains",
        &["PERIOD , PERIOD"],
    ),
];
const LAST_INPUTS: &[(&str, &[&str])] = &[
    ("resolve-uri", &["'a' , 'http://e/'", "words , 'http://e/'"]),
    (
        "asDGGS",
        &[
            "L1 , <http://w3id.org/tripletrail/dggs#h3Literal> , 5",
            "@PT , <http://w3id.org/tripletrail/dggs#h3Literal> , 15",
            "P1 , <http://w3id.org/tripletrail/dggs#h3Literal> , 15",
        ],
    ),
    ("latitude longitude ST_X ST_Y ST_Z ST_M", &["@PTZ"]),
    (
        "geof:transform st:ST_Transform",
        &[
            "L1 , <http://www.opengis.net/def/crs/EPSG/0/3857>",
            "H1 , <http://www.opengis.net/def/crs/EPSG/0/31370>",
            "M1 , 3857",
        ],
    ),
    ("alphaShape", &["M2", "M2 , 0.1"]),
    ("ST_3DMakeBox ST_MakeBox2D", &["@PTZ , @PTZ"]),
    ("ST_AddPoint", &["H1 , @PT", "H1 , @PT , 1"]),
    ("ST_SetPoint", &["H1 , 1 , @PT"]),
    ("ST_AsLatLonText", &["@PT", "@PT , words"]),
    (
        "ST_Azimuth ST_Project",
        &["@PT , 'POINT(2 2)'^^geo:wktLiteral"],
    ),
    ("ST_Project", &["@PT , 100000 , 1"]),
    (
        "ST_BdMPolyFromText ST_BdPolyFromText",
        &[
            "'MULTILINESTRING((0 0,1 0,1 1,0 0))' , 4326",
            "wktlines , 4326",
        ],
    ),
    (
        "ST_GeogFromWKB ST_GeomFromEWKB ST_GeomFromWKB ST_LineFromWKB ST_LinestringFromWKB ST_WKBToSQL",
        &["wkb"],
    ),
    (
        "ST_PointFromWKB",
        &["'0101000000000000000000F03F000000000000F03F'", "wkb"],
    ),
    ("ST_GeomFromTWKB", &["twkb"]),
    (
        "ST_GeomCollFromText",
        &["'GEOMETRYCOLLECTION(POINT(1 1))'", "collection"],
    ),
    ("ST_PointFromText", &["'POINT(1 1)'", "wkt"]),
    (
        "ST_GeomFromMARC21",
        &["st:ST_AsMARC21(st:ST_MakeEnvelope(1, 1, 2, 2))", "marc"],
    ),
    ("ST_Hexagon ST_Square", &["1 , 2 , 3"]),
    ("ST_InteriorRingN", &["holes , 2"]),
    ("ST_InterpolatePoint", &["Z1 , @PT"]),
    ("ST_LineLocatePoint", &["H1 , @PT"]),
    ("ST_LocateAlong", &["Z1 , 5", "Z1 , 5 , 1"]),
    (
        "ST_LocateBetween",
        &["Z1 , 5 , 15000", "Z1 , 5 , 15000 , 1"],
    ),
    ("ST_LocateBetweenElevations", &["Z1 , 1 , 4"]),
    (
        "ST_TransformPipeline ST_InverseTransformPipeline",
        &[
            "H1 , '+proj=pipeline +step +proj=unitconvert +xy_in=deg +xy_out=rad +step +proj=utm +zone=31 +ellps=GRS80'",
            "H1 , words",
        ],
    ),
    (
        "ST_LineFromEncodedPolyline",
        &["'_p~iF~ps|U_ulLnnqC_mqNvxq`@'", "polyline"],
    ),
    ("ST_MakeEnvelope", &["1 , 1 , 2 , 2"]),
    ("ST_MakePoint ST_Point", &["1 , 2"]),
    ("ST_MakePointM ST_PointM ST_PointZ", &["1 , 2 , 3"]),
    ("ST_PointZM", &["1 , 2 , 3 , 4"]),
    ("ST_MakePolygon ST_Polygon", &["ring", "ring , 4326"]),
    ("ST_MakeSolid", &["cube", "patches"]),
    ("ST_NumPatches", &["cube", "patches"]),
    ("ST_PatchN", &["cube , 1", "patches , 2"]),
    ("ST_PointInsideCircle", &["@PT , 1 , 1 , 5"]),
    ("ST_RelateMatch", &["'101202FFF' , 'TTTTTTFFF'"]),
    (
        "ST_Scroll",
        &[
            "ring , 'POINT(0.0005 1.5)'^^geo:wktLiteral",
            "square , 'POINT(1 0)'^^geo:wktLiteral",
        ],
    ),
    ("ST_TileEnvelope", &["5 , 1 , 1"]),
    ("st:srs", &["4326 , 'srname'", "4326 , 'srtext'", "4326"]),
    (
        "byte dateTimeStamp decimal int long negativeInteger nonNegativeInteger nonPositiveInteger \
      positiveInteger short unsignedByte unsignedInt unsignedLong unsignedShort",
        &["1", "-1", "NOW()", "digits"],
    ),
    ("cosine dot l2", &["small , small", "vector , vector2"]),
    (
        "daysBetween monthsBetween",
        &["'2020-02-03T00:00:00Z'^^xsd:dateTime , NOW()"],
    ),
    (
        "formatDate dateFormat",
        &["NOW() , 'yyyy'", "NOW() , words"],
    ),
    (
        "parseDate",
        &["'03.02.2020' , 'dd.MM.yyyy'", "words , words"],
    ),
    (
        "geomBetweenKm",
        &["L1 , 0.1 , 0.9 , '0:0.0 1:1.0'", "L1 , 100 , 40000 , kms"],
    ),
    (
        "intrinsicAt locate",
        &[
            "L1 , 'POINT(1 1)'^^geo:wktLiteral",
            "M1 , 'POINT(1 1)'^^geo:wktLiteral",
        ],
    ),
    (
        "intrinsicAtKm",
        &["L1 , 0.5 , '0:0.0 1:1.0'", "L1 , 40000 , kms"],
    ),
    ("kmAt", &["L1 , 0.5 , '0:0.0 1:1.0'", "L1 , 0.5 , kms"]),
    ("offsetGeom", &["L1 , 0.2 , 0.5 , 2", "L2 , 0 , 1 , 100000"]),
    ("isInstant isOpenStart isOpenEnd", &["NOW()", "PERIOD"]),
    ("localname namespace", &["<urn:a:b>", "name"]),
    ("bnode", &["<urn:a:b>", "BNODE()", "name"]),
    ("literal", &["words , xsd:string", "words , 'en'"]),
    ("entity", &["'http://e/' , words", "name , words"]),
    ("next previous cardinal", &["rdf:_2", "name"]),
    ("forward backward", &["rdf:_9 , 2"]),
    ("format-integer", &["1000000 , '#,##0'", "1000000 , '1'"]),
    ("convertLatLon", &["50.1 , 4.2"]),
    ("convertLatLonBox", &["50.1 , 4.2 , 51.0 , 5.0"]),
    (
        "azimuth azimuthDeg greatCircle",
        &[
            "50.1 , 4.2 , 51.0 , 5.0",
            "50.1 , 4.2 , 51.0 , 5.0 , uom:metre",
        ],
    ),
    (
        "greatCircleGeom distance",
        &[
            "'POINT(1 1)'^^geo:wktLiteral , 'POINT(2 2)'^^geo:wktLiteral , uom:metre",
            "L1 , L2 , uom:metre",
        ],
    ),
    ("transformDatatype", &["L1 , geo:gmlLiteral"]),
    (
        "transformSRS",
        &["L1 , <http://www.opengis.net/def/crs/EPSG/0/3857>"],
    ),
    (
        "transform",
        &["L1 , geo:gmlLiteral , <http://www.opengis.net/def/crs/EPSG/0/3857>"],
    ),
];
/// Takes no argument, or only ends the query.
const NO_ARGUMENTS: [&str; 10] = [
    "now",
    "ns/bnode",
    "pi",
    "current-dateTime",
    "implicit-timezone",
    "error",
    "e",
    "currentTimeMillis",
    "generateUUID",
    "random",
];
const PERIOD: &str = "tt:period('2020-02-03T00:00:00Z'^^xsd:dateTime, NOW())";

/// The numbers of arguments of the lines of `argument_counts.txt`, by name. Up to three of a
/// function that takes any number.
fn counts() -> BTreeMap<String, Vec<usize>> {
    let mut counts = BTreeMap::new();
    let mut takes = Vec::new();
    for line in include_str!("../../tripletrail/src/argument_counts.txt").lines() {
        if let Some(names) = line.strip_prefix("  ") {
            counts.extend(names.split(' ').map(|n| (n.to_owned(), takes.clone())));
        } else {
            takes = line
                .trim_end_matches(':')
                .split(' ')
                .flat_map(
                    |part| match (part.strip_suffix('+'), part.split_once('-')) {
                        (Some(from), _) => (from.parse().unwrap()..=3).collect::<Vec<usize>>(),
                        (_, Some((from, to))) => {
                            (from.parse().unwrap()..=to.parse().unwrap()).collect()
                        }
                        _ => vec![part.parse().unwrap()],
                    },
                )
                .collect();
        }
    }
    counts
}

fn short(iri: &str) -> String {
    for (prefix, namespace) in PREFIXES.lines().filter_map(|l| {
        let (prefix, iri) = l.strip_prefix("PREFIX ")?.split_once(": <")?;
        Some((prefix, iri.trim_end_matches('>')))
    }) {
        if let Some(local) = iri.strip_prefix(namespace) {
            return format!("{prefix}:{local}");
        }
    }
    format!("<{iri}>")
}

fn functions() -> Vec<Probe> {
    let counts = counts();
    let mut names: Vec<String> = tripletrail::extension_functions()
        .iter()
        .map(|n| short(n.as_str()))
        .collect();
    names.sort();
    names.dedup();
    let mut probes = Vec::new();
    for name in names {
        if NO_ARGUMENTS
            .iter()
            .any(|n| name.ends_with(&format!("#{n}>")) || name.ends_with(&format!("/{n}>")))
        {
            continue;
        }
        let own: Vec<&str> = OWN_INPUTS
            .iter()
            .chain(LAST_INPUTS)
            .filter(|(n, _)| {
                n.split_whitespace().any(|n| {
                    n == name
                        || ["#", "/", ":"]
                            .iter()
                            .any(|b| name.trim_end_matches('>').ends_with(&format!("{b}{n}")))
                })
            })
            .flat_map(|(_, inputs)| inputs.iter().copied())
            .collect();
        let mut inputs: Vec<Vec<String>> = own
            .iter()
            .map(|i| {
                i.split(" , ")
                    .map(|a| {
                        a.replace("PERIOD", PERIOD)
                            .replace("@PTZ", "\"POINT ZM(1 1 1 1)\"^^geo:wktLiteral")
                            .replace("@PT", "\"POINT(1 1)\"^^geo:wktLiteral")
                    })
                    .collect()
            })
            .collect();
        let geometry = name.starts_with("st:") || name.starts_with("geof:");
        for n in counts.get(&name).cloned().unwrap_or_else(|| vec![1, 2, 3]) {
            inputs.extend(arguments(geometry, n));
            // These take geometries, texts, or both.
            if [
                "tt:",
                "<http://w3id.org/",
                "<http://jena.apache.org/function/spatial",
            ]
            .iter()
            .any(|s| name.starts_with(s))
            {
                inputs.extend(arguments(true, n));
            }
        }
        for args in inputs {
            let call: Vec<String> = args
                .iter()
                .map(|a| {
                    if LITERALS.contains_key(a.as_str()) {
                        format!("⟦{a}⟧")
                    } else {
                        a.clone()
                    }
                })
                .collect();
            probes.push(Probe::query(
                format!("function {name}"),
                args.join(", "),
                &format!(
                    "SELECT (STRLEN(STR({name}({}))) + 1 AS ?n) {{}}",
                    call.join(", ")
                ),
            ));
        }
    }
    probes
}

/// 4e8 rows of ?x and ?y.
const CROSS: &str = "?a <urn:val> ?x . ?b <urn:val> ?y .";

fn aggregates() -> Vec<Probe> {
    let mut names: Vec<String> = tripletrail::extension_aggregates()
        .iter()
        .map(|n| short(n.as_str()))
        .collect();
    names.extend(
        [
            "COUNT",
            "SUM",
            "MIN",
            "MAX",
            "AVG",
            "SAMPLE",
            "GROUP_CONCAT",
        ]
        .map(str::to_owned),
    );
    let mut probes = Vec::new();
    for name in names {
        for (value, more) in [
            ("?x * 20000 + ?y", ""),
            ("?x * 20000 + ?y", ", 0.5"),
            ("?x * 20000 + ?y", ", ?x"),
            ("?x * 20000 + ?y", ", 100000000"),
            ("CONCAT(STR(?x), \"-\", STR(?y))", ""),
            ("st:ST_Point(?x / 1000, ?y / 1000)", ""),
            ("st:ST_Point(?x / 1000, ?y / 1000)", ", 0.5"),
            ("st:ST_Buffer(st:ST_Point(?x / 1000, ?y / 1000), 1.0)", ""),
            (
                "xsd:dateTime(CONCAT(STR(2000 + ?x), \"-01-01T00:00:00Z\"))",
                "",
            ),
            (
                "tt:period(xsd:dateTime(CONCAT(STR(2000 + ?x), \"-01-01T00:00:00Z\")), NOW())",
                "",
            ),
        ] {
            // With a second argument these are functions of two geometries.
            if !more.is_empty()
                && ["st:ST_MakeLine", "st:ST_Union", "st:ST_Collect"].contains(&name.as_str())
            {
                continue;
            }
            probes.push(Probe::query(
format!("aggregate {name}"),
format!("{value}{more}"),
&format!("SELECT (STRLEN(STR({name}(?v{more}))) + 1 AS ?n) {{ {CROSS} BIND({value} AS ?v) }}"),
));
        }
    }
    probes
}

// ---- The services.

/// What stands between `from` and `to` in `source`.
fn between<'a>(source: &'a str, from: &str, to: &str) -> &'a str {
    let rest = source
        .split_once(from)
        .unwrap_or_else(|| panic!("no {from}"))
        .1;
    rest.split_once(to).unwrap_or_else(|| panic!("no {to}")).0
}

fn quoted(source: &str) -> Vec<String> {
    source
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// The routing functions, as `pgr:pgr_dijkstra` and `tt:route`.
fn routing_functions() -> Vec<String> {
    let source = include_str!("../../tripletrail-pgr/src/request.rs");
    let listed = |list: &str| quoted(between(source, &format!("{list}: &[&str] = &["), "];"));
    let borrowed = listed("pub const PGROUTING_FUNCTIONS")
        .into_iter()
        .map(|n| format!("pgr:pgr_{n}"));
    let own = listed("pub const OWN_FUNCTIONS")
        .into_iter()
        .map(|n| format!("tt:{n}"));
    borrowed.chain(own).collect()
}

fn geometry_functions() -> Vec<String> {
    let source = include_str!("../../tripletrail/src/st_service.rs");
    let names = quoted(between(
        source,
        "const ST_SERVICE_FUNCTIONS: &[&str] = &[",
        "];",
    ));
    names
        .into_iter()
        .map(|n| {
            if n.contains(':') {
                n
            } else {
                format!("st:{n}")
            }
        })
        .collect()
}

fn window_functions() -> Vec<String> {
    let source = include_str!("../../tripletrail/src/window.rs");
    let arms = between(source, "let f = match name {", "\n    };");
    arms.lines()
        .filter(|l| l.starts_with("        \"") && l.contains("=>"))
        .flat_map(|l| quoted(l.split("=>").next().unwrap()))
        .collect()
}

/// Every road, with every column an edge can have.
const EDGES: &str = "{ SELECT ?id ?source ?target ?cost ?reverse_cost ?capacity ?reverse_capacity ?x1 ?y1 ?x2 ?y2 {
  ?id <urn:from> ?source ; <urn:to> ?target ; <urn:len> ?cost .
  ?source <urn:geom> ?a . ?target <urn:geom> ?b .
  BIND(?cost AS ?reverse_cost) BIND(100 AS ?capacity) BIND(100 AS ?reverse_capacity)
  BIND(st:ST_X(?a) AS ?x1) BIND(st:ST_Y(?a) AS ?y1) BIND(st:ST_X(?b) AS ?x2) BIND(st:ST_Y(?b) AS ?y2) } }";
/// Every road once for each of 50 others: 350,000 edges.
const MANY_EDGES: &str = "{ SELECT ?id ?source ?target ?cost {
  ?e <urn:from> ?source ; <urn:len> ?cost . ?z <urn:grp> <urn:g1> ; <urn:val> ?n FILTER(?n < 2500)
  ?e <urn:to> ?target . BIND(CONCAT(STR(?e), STR(?n)) AS ?id) } }";
const LINES: &str = "{ SELECT ?id ?source ?target ?geom {
  ?id <urn:from> ?source ; <urn:to> ?target . ?source <urn:geom> ?a . ?target <urn:geom> ?b .
  BIND(st:ST_MakeLine(?a, ?b) AS ?geom) } }";
const STARTS: &str = "{ SELECT DISTINCT ?s { ?q <urn:from> ?s } }";
const ENDS: &str = "{ SELECT DISTINCT ?t { ?r <urn:from> ?t } }";
const ONE: &str = "pgr:directed false ; pgr:start_vid <urn:v0_0> ; pgr:end_vid <urn:v59_59>";

/// Inputs of the routing functions that take others than edges, starts and ends: the names, then
/// the parameters, then the sub-selects.
const ROUTING_INPUTS: &[(&str, &str, &str)] = &[
    ("pgr:pgr_TSP", "", "MATRIX"),
    (
        "pgr:pgr_TSPeuclidean",
        "",
        "{ SELECT ?id ?x ?y { ?id <urn:geom> ?g BIND(st:ST_X(?g) AS ?x) BIND(st:ST_Y(?g) AS ?y) } }",
    ),
    (
        "pgr:pgr_findCloseEdges",
        "pgr:tolerance 1000 ; pgr:cap 1000",
        "LINES { SELECT ?pid (?p AS ?geom) { ?pid <urn:geom> ?p } }",
    ),
    ("pgr:pgr_findCloseEdges", "pgr:tolerance 1000 ; pgr:point \"POINT(5 50)\"^^geo:wktLiteral", "LINES"),
    (
        "pgr:pgr_pickDeliver",
        "pgr:max_cycles 1000000",
        "{ SELECT ?id (1 AS ?demand) (?n AS ?p_node_id) (0 AS ?p_open) (1000000 AS ?p_close)
           (1499 - ?n AS ?d_node_id) (0 AS ?d_open) (1000000 AS ?d_close) { ?id <urn:val> ?n FILTER(?n < 1500) } }
         VEHICLES MATRIX",
    ),
    (
        "pgr:pgr_pickDeliverEuclidean",
        "pgr:max_cycles 1000000",
        "{ SELECT ?id (1 AS ?demand) (?n AS ?p_x) (0 AS ?p_y) (0 AS ?p_open) (1000000 AS ?p_close)
           (1499 - ?n AS ?d_x) (5 AS ?d_y) (0 AS ?d_open) (1000000 AS ?d_close) { ?id <urn:val> ?n FILTER(?n < 1500) } }
         { SELECT ?id (100 AS ?capacity) (0 AS ?start_x) (0 AS ?start_y) (0 AS ?start_open) (1000000 AS ?start_close)
           { ?id <urn:val> ?n FILTER(?n < 1500) } }",
    ),
    (
        "pgr:pgr_vrpOneDepot",
        "pgr:depot_id <urn:b0>",
        "{ SELECT ?id (?n AS ?x) (?n AS ?y) (1 AS ?order_unit) (0 AS ?open_time) (1000000 AS ?close_time) (0 AS ?service_time)
           { ?id <urn:val> ?n FILTER(?n < 1500) } }
         { SELECT ?vehicle_id (100 AS ?capacity) { ?vehicle_id <urn:val> ?n FILTER(?n < 1500) } }",
    ),
    (
        "pgr:pgr_withPoints pgr:pgr_withPointsCost pgr:pgr_withPointsKSP pgr:pgr_trsp_withPoints",
        "ONE ; pgr:K 100000000",
        "EDGES PLACES",
    ),
    (
        "pgr:pgr_withPoints pgr:pgr_withPointsCost pgr:pgr_withPointsKSP pgr:pgr_trsp_withPoints",
        "pgr:directed false ; pgr:start_vid ?s ; pgr:end_vid ?t",
        "EDGES PLACES STARTS ENDS",
    ),
    (
        "pgr:pgr_withPointsCostMatrix pgr:pgr_withPointsDD",
        "pgr:directed false ; pgr:start_vid ?s ; pgr:distance 100000",
        "EDGES PLACES STARTS",
    ),
    (
        "pgr:pgr_withPointsVia pgr:pgr_trspVia_withPoints",
        "pgr:directed false ; VIAS",
        "EDGES PLACES",
    ),
    (
        "tt:compatibilityReport tt:compatibilityShapes",
        "tt:vehicle <urn:truck> ; tt:rules <urn:rules>",
        "EDGES",
    ),
    ("tt:compatibilityShapes", "tt:vehicle <urn:truck> ; tt:rules <urn:rules>", ""),
    ("tt:route", "ONE ; tt:vehicle <urn:truck> ; tt:rules <urn:rules>", "EDGES"),
    ("tt:compatibilityReport", "tt:constraint \"?cost > 5\"", "MANY"),
    (
        "tt:paretoRoutes",
        "ONE ; tt:criteria \"c_a c_b\" ; tt:max_paths 100000000",
        "{ SELECT ?id ?source ?target ?cost ?c_a ?c_b { ?id <urn:from> ?source ; <urn:to> ?target ; <urn:len> ?cost .
           BIND(STRLEN(STR(?id)) AS ?c_a) BIND(30 - STRLEN(STR(?source)) AS ?c_b) } }",
    ),
    (
        "tt:refine",
        "pgr:start_vid <urn:v0_0> ; pgr:end_vid <urn:v59_59> ; pgr:directed false",
        "EDGES { SELECT ?coarse_edge { ?coarse_edge <urn:len> ?l } } MAPPING",
    ),
    (
        "tt:routeHierarchical",
        "ONE",
        "EDGES MAPPING { SELECT ?fine_id ?fine_source ?fine_target ?fine_cost {
           ?fine_id <urn:from> ?fine_source ; <urn:to> ?fine_target ; <urn:len> ?fine_cost } }",
    ),
    (
        "tt:routeAt",
        "ONE ; tt:departure 0",
        "EDGES { SELECT ?edge ?t_from ?t_to ?t_cost { ?edge <urn:len> ?l . ?z <urn:grp> <urn:g1> ; <urn:val> ?t_from
           BIND(?t_from + 1 AS ?t_to) BIND(5 AS ?t_cost) } }",
    ),
    ("tt:shaclRules", "tt:shapes <urn:shapes>", ""),
    ("pgr:pgr_articulationPoints pgr:pgr_bridges", "", "TREE"),
    ("pgr:pgr_makeConnected", "", "ROWS"),
    ("pgr:pgr_separateCrossing pgr:pgr_separateTouching tt:checkTopology", "pgr:tolerance 0.0001", "CROSSED"),
    ("tt:checkTopology", "", "CROSSED"),
];
/// The roads along a row, and those that join the rows at their start.
const TREE: &str = "{ SELECT ?id ?source ?target ?cost { ?id <urn:from> ?source ; <urn:to> ?target ; <urn:len> ?cost
  FILTER(STRBEFORE(STR(?source), \"_\") = STRBEFORE(STR(?target), \"_\") || STRENDS(STR(?source), \"_0\")) } }";
const ROWS_ONLY: &str = "{ SELECT ?id ?source ?target ?cost { ?id <urn:from> ?source ; <urn:to> ?target ; <urn:len> ?cost
  FILTER(STRBEFORE(STR(?source), \"_\") = STRBEFORE(STR(?target), \"_\")) } }";
/// A line through each vertex, which crosses those of the vertices around it.
const CROSSED: &str = "{ SELECT ?id ?source ?target ?cost ?geom { ?id <urn:from> ?source ; <urn:to> ?target ; <urn:len> ?cost .
  ?source <urn:geom> ?a . ?target <urn:geom> ?b
  BIND(st:ST_MakeLine(st:ST_Point(st:ST_X(?a) - 0.0007, st:ST_Y(?a) - 0.0004), st:ST_Point(st:ST_X(?b) + 0.0011, st:ST_Y(?b) + 0.0006)) AS ?geom) } }";
/// A cost between every two of 1,500 places.
const MATRIX: &str =
    "{ SELECT ?start_vid ?end_vid ?agg_cost { ?a <urn:val> ?start_vid . ?b <urn:val> ?end_vid
  FILTER(?start_vid < 1500 && ?end_vid < 1500) BIND(ABS(?start_vid - ?end_vid) AS ?agg_cost) } }";
const VEHICLES: &str = "{ SELECT ?id (100 AS ?capacity) (0 AS ?start_node_id) (0 AS ?start_open) (1000000 AS ?start_close)
  { ?id <urn:val> ?n FILTER(?n < 1500) } }";
/// Fifty points on each of 400 roads.
const PLACES: &str = "{ SELECT ?pid ?edge ?fraction { ?pid <urn:val> ?n FILTER(?n < 20000)
  BIND(IRI(CONCAT(\"urn:e\", STR(FLOOR(?n / 1000)), \"_\", STR(FLOOR(?n / 50) - 20 * FLOOR(?n / 1000)), \"_\",
    STR(FLOOR(?n / 1000) + 1), \"_\", STR(FLOOR(?n / 50) - 20 * FLOOR(?n / 1000)))) AS ?edge)
  BIND((?n - 50 * FLOOR(?n / 50) + 1) / 52 AS ?fraction) } }";
const MAPPING: &str = "{ SELECT ?coarse_edge ?fine_edge { ?coarse_edge <urn:len> ?l BIND(?coarse_edge AS ?fine_edge) } }";

/// Result columns to try: the message of a function without the first lists its own.
const COLUMNS: &[&str] = &[
    "pgr:seq",
    "pgr:agg_cost",
    "pgr:node",
    "pgr:id",
    "pgr:edge",
    "pgr:vertex_id",
    "pgr:edge_id",
    "pgr:component",
    "pgr:vid",
    "tt:edges",
    "pgr:geom",
    "pgr:cost",
    "pgr:version",
    "tt:shapes",
];

fn routing() -> Vec<Probe> {
    let vertices = |step: usize, n: usize| {
        let all = (0..n).map(|i| format!("pgr:via <urn:v{}_{}>", i * step % 59, i * 91 % 57));
        all.collect::<Vec<_>>().join(" ; ")
    };
    let mut probes = Vec::new();
    for name in routing_functions() {
        let mut inputs: Vec<(String, String)> = ROUTING_INPUTS
            .iter()
            .filter(|(names, _, _)| names.split(' ').any(|n| n == name))
            .map(|(_, params, selects)| {
                let selects = [
                    ("EDGES", EDGES),
                    ("LINES", LINES),
                    ("MANY", MANY_EDGES),
                    ("MATRIX", MATRIX),
                    ("VEHICLES", VEHICLES),
                    ("PLACES", PLACES),
                    ("MAPPING", MAPPING),
                    ("STARTS", STARTS),
                    ("ENDS", ENDS),
                    ("TREE", TREE),
                    ("ROWS", ROWS_ONLY),
                    ("CROSSED", CROSSED),
                ]
                .iter()
                .fold((*selects).to_owned(), |s, (name, text)| {
                    s.replace(name, text)
                });
                (
                    params
                        .replace("ONE", ONE)
                        .replace("VIAS", &vertices(37, 1000)),
                    selects,
                )
            })
            .collect();
        for (params, selects) in [
            ("", EDGES.to_owned()),
            ("", LINES.to_owned()),
            ("pgr:directed false", MANY_EDGES.to_owned()),
            (ONE, EDGES.to_owned()),
            (ONE, MANY_EDGES.to_owned()),
            (
                "pgr:directed false ; pgr:start_vid <urn:v0_0> ; pgr:distance 100000",
                EDGES.to_owned(),
            ),
            (
                "pgr:directed false ; pgr:start_vid ?s ; pgr:distance 100000",
                format!("{EDGES} {STARTS}"),
            ),
            (
                "pgr:directed false ; pgr:start_vid ?s ; pgr:end_vid ?t",
                format!("{EDGES} {STARTS} {ENDS}"),
            ),
        ] {
            inputs.push((params.to_owned(), selects));
        }
        inputs.push((
            format!("pgr:directed false ; {}", vertices(37, 3000)),
            EDGES.to_owned(),
        ));
        inputs.push((format!("{ONE} ; pgr:K 100000000"), EDGES.to_owned()));
        for (params, selects) in inputs {
            {
                let params = if params.is_empty() {
                    String::new()
                } else {
                    format!("{params} ; ")
                };
                probes.push(Probe {
columns: COLUMNS,
..Probe::query(
format!("routing {name}"),
format!(
                        "{} {} edges",
                        params.chars().take(120).collect::<String>(),
                        if selects.contains("urn:grp") { "many" } else { "all" }
                    ),
&format!("SELECT (COUNT(*) AS ?n) {{ SERVICE <http://w3id.org/tripletrail/pgr> {{ [] tt:function {name} ; {params}⟦⟧ ?result . {selects} }} }}"),
)});
            }
        }
    }
    probes
}

/// Geometries of the data, as rows ?id and ?geom.
const POINTS: &str = "{ SELECT ?id ?geom { ?id <urn:geom> ?geom } }";
const BOXES: &str =
    "{ SELECT ?id ?geom { ?id <urn:geom> ?p BIND(st:ST_Expand(?p, 0.01) AS ?geom) } }";
/// One of 20,000 points in each of 20,000 rows.
const LONG: &str = "{ SELECT ?id ?geom { ?id <urn:val> ?i BIND(⟦H1⟧ AS ?geom) } }";

const GEOMETRY_INPUTS: &[(&str, &str, &str)] = &[
    (
        "st:ST_HexagonGrid st:ST_SquareGrid",
        "st:geom \"POLYGON((0 0,1000 0,1000 1000,0 1000,0 0))\"^^geo:wktLiteral ; st:size 0.05",
        "",
    ),
    (
        "st:ST_ClusterDBSCAN",
        "st:eps 100 ; st:minpoints 5",
        "POINTS",
    ),
    ("st:ST_ClusterKMeans", "st:k 1000", "POINTS"),
    (
        "st:ST_ClusterKMeans",
        "st:k 2 ; st:max_radius 0.0001",
        "POINTS",
    ),
    (
        "st:ST_ClusterWithinWin st:ST_ClusterWithin",
        "st:distance 100",
        "POINTS",
    ),
    (
        "st:ST_CoverageSimplify st:ST_CoverageInvalidEdges",
        "st:tolerance 1",
        "BOXES",
    ),
    ("st:ST_CoverageClean", "st:gap_width 1", "BOXES"),
    ("tt:conflate", "st:tolerance 100", "LINES LINES"),
    (
        "st:ST_FromFlatGeobuf",
        "st:data ?data",
        "{ SELECT ?data { SERVICE <http://w3id.org/tripletrail/st> {
           [] st:function st:ST_AsFlatGeobuf ; st:flatgeobuf ?data . POINTS } } }",
    ),
    ("st:ST_Subdivide", "st:max_vertices 5", "LONG"),
];
const GEOMETRY_COLUMNS: &[&str] = &[
    "st:geom",
    "st:cluster_id",
    "st:mvt",
    "st:geobuf",
    "st:flatgeobuf",
    "st:srname",
    "st:valid",
    "st:source",
    "st:path",
];

fn geometry_services() -> Vec<Probe> {
    let mut probes = Vec::new();
    for name in geometry_functions() {
        let own = GEOMETRY_INPUTS
            .iter()
            .filter(|(names, _, _)| names.split(' ').any(|n| n == name));
        let general = [
            ("", "", "POINTS"),
            ("", "", "BOXES"),
            ("", "", "LINES"),
            ("", "", "LONG"),
            ("", "", ""),
        ];
        for (_, params, selects) in own.chain(&general) {
            let selects_as = selects
                .replace("POINTS", POINTS)
                .replace("BOXES", BOXES)
                .replace("LONG", LONG)
                .replace("LINES", LINES);
            {
                let params_as = if params.is_empty() {
                    String::new()
                } else {
                    format!("{params} ; ")
                };
                probes.push(Probe {
columns: GEOMETRY_COLUMNS,
..Probe::query(
format!("service {name}"),
format!("{params} {selects}"),
&format!("SELECT (COUNT(*) AS ?n) {{ SERVICE <http://w3id.org/tripletrail/st> {{ [] st:function {name} ; {params_as}⟦⟧ ?result . {selects_as} }} }}"),
)});
            }
        }
    }
    probes
}

fn windows_and_paths() -> Vec<Probe> {
    let mut probes = Vec::new();
    let one = "{ SELECT ?a ?x { ?a <urn:val> ?x } }";
    let cross = "{ SELECT ?a ?x { ?a <urn:val> ?x . ?b <urn:val> ?y } }";
    for name in window_functions() {
        for (rows, frame) in [(one, ""), (one, "win:rows (-10000 10000) ;"), (cross, "")] {
            for arguments in ["?r", "(?x ?r)", "(100000000 ?r)"] {
                probes.push(Probe::query(
format!("window win:{name}"),
format!("{arguments} {frame} {rows}"),
&format!("SELECT (COUNT(*) AS ?n) {{ SERVICE <http://w3id.org/tripletrail/window> {{ {rows} [] win:orderBy ?x ; {frame} win:{name} {arguments} }} }}"),
));
            }
        }
    }
    let many = "path:source ?s ; path:target ?t ; path:predicate <urn:next> ; path:length ?l";
    let pairs = "{ SELECT ?s { ?s <urn:val> ?i } } { SELECT ?t { ?t <urn:val> ?j } }";
    for (input, params, selects) in [
        (
            "shortest",
            "path:source <urn:b1> ; path:direction \"both\" ; path:step ?l",
            "",
        ),
        (
            "simple",
            "path:source <urn:b1> ; path:predicate <urn:next> ; path:mode \"simple\" ; path:length ?l",
            "",
        ),
        (
            "simple to nowhere",
            "path:source <urn:b1> ; path:target <urn:none> ; path:predicate <urn:next> ; path:mode \"simple\" ; path:length ?l",
            "",
        ),
        (
            "all",
            "path:source <urn:b1> ; path:predicate <urn:next> ; path:mode \"all\" ; path:maxLength 60 ; path:length ?l",
            "",
        ),
        ("pairs", many, pairs),
        (
            "edges",
            "path:source <urn:b1> ; path:step ?l",
            "{ SELECT ?a ?b { ?a <urn:grp> ?g . ?b <urn:grp> ?g } }",
        ),
    ] {
        probes.push(Probe::query(
format!("path {input}"),
params.to_owned(),
&format!("SELECT (COUNT(*) AS ?n) {{ SERVICE <http://w3id.org/tripletrail/path> {{ [] {params} . {selects} }} }}"),
));
    }
    probes
}

/// Several calls in one query, all open at once: each row of one opens the next. Together they
/// may take no more than one call.
fn calls_together() -> Vec<Probe> {
    // Each with a variable of the answer, `#` for the number of the call.
    let calls = [
        (
            "st",
            "?g#",
            r#"[] st:function st:ST_SquareGrid ; st:size 1.0 ; st:geom ?g# ; st:bounds "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((0 0,400 0,400 400,0 400,0 0))"^^geo:wktLiteral"#,
        ),
        (
            "pgr",
            "?v#",
            "[] pgr:function pgr:pgr_dijkstraCostMatrix ; pgr:directed false ; pgr:start_vid ?s ; pgr:end_vid ?v# ; pgr:agg_cost ?c# .
             { SELECT ?s { { SELECT DISTINCT ?s { ?q <urn:from> ?s } } } LIMIT 400 }
             { SELECT ?id ?source ?target ?cost { ?id <urn:from> ?source ; <urn:to> ?target ; <urn:len> ?cost } }",
        ),
        (
            "path",
            "?l#",
            "[] path:source <urn:b1> ; path:predicate <urn:next> ; path:step ?l# ; path:from ?f# ; path:to ?t#",
        ),
        (
            "window",
            "?r#",
            "{ SELECT ?a# ?x# { ?a# <urn:val> ?x# . ?b# <urn:grp> <urn:g1> } LIMIT 100000 } [] win:orderBy ?x# ; win:rowNumber ?r#",
        ),
    ];
    let mut probes = Vec::new();
    for (service, variable, call) in calls {
        for n in [1, 20, 60] {
            let all: Vec<String> = (0..n)
                .map(|i| {
                    let one = format!("{{ SELECT {variable} {{ SERVICE <http://w3id.org/tripletrail/{service}> {{ {call} }} }} }}");
                    one.replace('#', &i.to_string())
                })
                .collect();
            // The names of the services have no `#`; those of the vocabularies are prefixes.
            probes.push(Probe::query(
                format!("together {service}"),
                format!("{n} calls"),
                &format!(
                    "SELECT (COUNT(*) AS ?n) {{ SELECT * {{ {} }} LIMIT 1 }}",
                    all.join(" LATERAL ")
                ),
            ));
        }
    }
    probes
}

// ---- The routes and the formats.

const JSON: &str = "application/json";
const TURTLE: &str = "text/turtle";
const FORM: &str = "application/x-www-form-urlencoded";
const QUERY: &str = "application/sparql-query";
const UPDATE: &str = "application/sparql-update";

const SHAPES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <urn:ex:> .
ex:S a sh:NodeShape ; sh:targetSubjectsOf <urn:val> ; ";
const COSTLY_SHAPE: &str = "sh:sparql [ sh:select \"SELECT $this ?value { $this <urn:val> ?x . ?b <urn:val> ?value }\" ] .";
const COSTLY_RULE: &str = "sh:rule [ a sh:SPARQLRule ; sh:construct \"CONSTRUCT { $this <urn:z> ?y } { ?b <urn:val> ?y }\" ] .";
const COSTLY_UPDATE: &str =
    "INSERT { GRAPH <urn:new> { ?a <urn:z> ?b } } WHERE { ?a <urn:val> ?x . ?b <urn:val> ?y }";
const COSTLY_COUNT: &str = "SELECT (COUNT(*) AS ?n) { ?a <urn:val> ?x . ?b <urn:val> ?y . ?c <urn:val> ?z FILTER(?x * ?y * ?z = -1) }";
const COSTLY_ROWS: &str = "SELECT * { ?a <urn:val> ?x . ?b <urn:val> ?y }";

/// The workspace of each server, as it is made.
fn workspace() -> String {
    let data: String = (0..5000)
        .map(|i| format!("<urn:a{i}> <urn:val> {i} .\n"))
        .collect();
    serde_json::json!({ "name": "w", "files": {
        "data/a.ttl": data,
        "rules/r.ttl": format!("{SHAPES}{COSTLY_RULE}"),
        "shapes/s.ttl": format!("{SHAPES}{COSTLY_SHAPE}"),
        "updates/u.ru": COSTLY_UPDATE,
        "pipeline.yaml": "name: a\nsteps:\n  - load: data/a.ttl\n  - update: updates/u.ru\n",
    } })
    .to_string()
}

/// The routes that take no input a caller could make heavy, with the reason.
const NO_INPUT: &[(&str, &str)] = &[
    ("/$/ping", "answers \"ok\""),
    ("/$/ready", "says whether the datasets are open"),
    ("/$/role/{}", "says whether it leads"),
    ("/$/status", "the state of the server"),
    ("/$/server", "the version"),
    ("/$/license", "the licence"),
    ("/$/metrics", "counters"),
    ("/$/sleep", "waits as long as it is told, up to a bound"),
    ("/$/logs", "the last lines of the log"),
    ("/$/backups-list", "the names of the backups"),
    ("/$/ui/**", "files of the web UI"),
    ("/~/**", "files of the tools app"),
    ("/protocol", "a number"),
    (
        "/$/access/**",
        "the access rules of a server with an access file",
    ),
    ("/$/limits", "the limits file"),
    ("/$/limits/{}", "the limits file"),
    (
        "/$/datasets/{}/snapshot",
        "an administrator's copy of the store's files",
    ),
    ("/$/datasets/{}/swap", "exchanges the names of two datasets"),
    ("/$/datasets/{}/empty-collections", "a setting"),
    ("/$/datasets/{}/generated-shapes", "a setting"),
    ("/$/datasets/{}/on-violation", "a setting"),
    (
        "/$/backups/{}/verify",
        "reads a backup in a task, for an administrator",
    ),
    (
        "/$/workspaces/{}/pull",
        "an administrator's pull from a git server",
    ),
    (
        "/$/workspaces/{}/pipeline/{}/complete",
        "the end of a step in Python",
    ),
    ("/$/workspaces/{}/history/{}", "a run of the history"),
    (
        "/$/workspaces/{}/pipeline/blame",
        "a look-up in the runs of the history",
    ),
    ("/{}/search/similar", "needs vectors in the data"),
    ("/{}/data-shape", "in no server without a pack"),
    ("/**", "describes an IRI as `/{}/describe` does"),
];

/// What is asked of each route: its pattern in `routes.rs`, the method, the path, the type and the
/// body. Every route has one here or in [`NO_INPUT`], and is sent [`BODIES`] as well.
fn asked_of_routes() -> Vec<(&'static str, &'static str, String, &'static str, String)> {
    let count = percent(COSTLY_COUNT);
    let rows = percent(COSTLY_ROWS);
    let shape = format!("{SHAPES}{COSTLY_SHAPE}");
    let none = String::new;
    let get = |route: &'static str, path: String| (route, "GET", path, "text/plain", String::new());
    let mut all = Vec::new();
    all.extend([
        get("/", "/".into()),
        get("/{}", format!("/ds?query={count}")),
        get("/{}", "/ds".into()),
        get("/{}/sparql", format!("/ds/sparql?query={rows}")),
        ("/{}/query", "POST", "/ds/query".into(), QUERY, COSTLY_COUNT.into()),
        ("/{}/query", "POST", "/ds/query".into(), FORM, format!("query={count}")),
        ("/{}/update", "POST", "/ds/update".into(), UPDATE, COSTLY_UPDATE.into()),
        get("/{}/data", "/ds/data?default".into()),
        get("/{}/get", "/ds/get?default".into()),
        get("/{}/explain", format!("/ds/explain?query={count}")),
        get("/{}/why-empty", format!("/ds/why-empty?query={count}")),
        get("/{}/void", "/ds/void".into()),
        get("/{}/describe", "/ds/describe?iri=urn:b1".into()),
        ("/{}/graphql", "POST", "/ds/graphql".into(), JSON, "{\"query\":\"{__schema{types{name}}}\"}".into()),
        ("/{}/shacl", "POST", "/ds/shacl".into(), TURTLE, shape.clone()),
        ("/{}/patch", "POST", "/ds/patch".into(), "application/rdf-patch", "TX .\nTC .\n".into()),
        ("/{}/mcp", "POST", "/ds/mcp".into(), JSON, serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "sparql_query", "arguments": { "query": COSTLY_ROWS } },
        }).to_string()),
        get("/{}/examples", "/ds/examples".into()),
        get("/{}/data-shape", "/ds/data-shape".into()),
        get("/{}/ogc/**", "/ds/ogc/collections".into()),
        get("/{}/tiles/**", "/ds/tiles/all/0/0/0.mvt".into()),
        get("/{}/api/**", "/ds/api/openapi.json".into()),
        ("/{}/import/**", "POST", "/ds/import?name=a.csv".into(), "text/csv", "⟦csv⟧".into()),
        get("/{}/search/labels", "/ds/search/labels?limit=100&q=1".into()),
        get("/{}/search/classes", "/ds/search/classes".into()),
        get("/{}/search/graphs", "/ds/search/graphs?class=Thing".into()),
        get("/{}/search/results", format!("/ds/search/results?limit=1000&m={}", percent("{\"class\":\"Thing\"}"))),
        get("/{}/search/sparql", format!("/ds/search/sparql?m={}", percent("{\"class\":\"Thing\"}"))),
        get("/{}/search/values", format!("/ds/search/values?key=val&m={}", percent("{\"class\":\"Thing\"}"))),
        get("/{}/search/similar", "/ds/search/similar?iri=urn:b1&limit=1000".into()),
        get("/{}/search/vectors", "/ds/search/vectors".into()),
        get("/.well-known/void", "/.well-known/void".into()),
        get("/.well-known/dcat", "/.well-known/dcat".into()),
        get("/$/replication/{}/**", "/$/replication/ds".into()),
        get("/$/access/**", "/$/access".into()),
        get("/$/limits", "/$/limits".into()),
        get("/$/limits/{}", "/$/limits/x".into()),
        get("/$/datasets", "/$/datasets".into()),
        get("/$/datasets/{}", "/$/datasets/ds".into()),
        get("/$/datasets/{}/profile", "/$/datasets/ds/profile".into()),
        get("/$/datasets/{}/shapes/**", "/$/datasets/ds/shapes".into()),
        ("/$/datasets/{}/shapes/**", "POST", "/$/datasets/ds/shapes/sparql".into(), QUERY,
         "SELECT (COUNT(*) AS ?n) { ?a ?b ?c . ?d ?e ?f . ?g ?h ?i . ?j ?k ?l FILTER(?a = ?l && STRLEN(STR(?d)) = -1) }".into()),
        ("/$/datasets/{}/validate", "POST", "/$/datasets/ds/validate?shapes=urn:checks".into(), FORM, none()),
        ("/$/datasets/{}/infer", "POST", "/$/datasets/ds/infer?shapes=urn:shapes".into(), FORM, none()),
        ("/$/datasets/{}/swap", "POST", "/$/datasets/ds/swap".into(), JSON, none()),
        ("/$/datasets/{}/snapshot", "POST", "/$/datasets/ds/snapshot".into(), JSON, none()),
        ("/$/datasets/{}/entailment", "POST", "/$/datasets/ds/entailment?entailment=none".into(), FORM, none()),
        get("/$/datasets/{}/generated-shapes", "/$/datasets/ds/generated-shapes".into()),
        get("/$/datasets/{}/upgrade", "/$/datasets/ds/upgrade".into()),
        ("/$/backup/{}", "POST", "/$/backup/ds".into(), JSON, none()),
        ("/$/compact/{}", "POST", "/$/compact/ds".into(), JSON, none()),
        get("/$/validate/{}", format!("/$/validate/query?query={count}")),
        ("/$/digest/{}", "POST", "/$/digest/ds".into(), JSON, none()),
        ("/$/diff/{}", "POST", "/$/diff/ds?to=ds".into(), JSON, none()),
        ("/$/backups/{}/verify", "POST", "/$/backups/x/verify".into(), JSON, none()),
        get("/$/tasks", "/$/tasks".into()),
        get("/$/tasks/{}", "/$/tasks/1".into()),
        get("/$/stats", "/$/stats".into()),
        get("/$/stats/{}", "/$/stats/ds".into()),
        get("/$/sso/**", "/$/sso".into()),
        get("/protocol", "/protocol".into()),
        get("/repositories", "/repositories".into()),
        get("/repositories/{}/**", format!("/repositories/ds?query={count}")),
        get("/repositories/{}/**", "/repositories/ds/statements".into()),
        get("/**", "/id/x/y".into()),
    ]);
    for (route, method, rest, content_type, body) in [
        ("", "GET", "", JSON, none()),
        ("/{}", "GET", "/WORKSPACE", JSON, none()),
        ("/{}/history", "GET", "/WORKSPACE/history", JSON, none()),
        ("/{}/history/{}", "GET", "/WORKSPACE/history/1", JSON, none()),
        ("/{}/pull", "POST", "/WORKSPACE/pull", JSON, none()),
        ("/{}/files/**", "GET", "/WORKSPACE/files/data/a.ttl", JSON, none()),
        ("/{}/files/**", "PUT", "/WORKSPACE/files/data/b.ttl", TURTLE, "⟦long turtle⟧".into()),
        ("/{}/sample", "POST", "/WORKSPACE/sample", JSON, "{\"dataset\":\"ds\",\"classes\":[\"urn:Thing\"],\"instances\":100000,\"hops\":5,\"perNode\":100000}".into()),
        ("/{}/overlay/**", "GET", "/WORKSPACE/overlay", JSON, none()),
        ("/{}/validate", "POST", "/WORKSPACE/validate", JSON, none()),
        ("/{}/infer", "POST", "/WORKSPACE/infer", JSON, none()),
        ("/{}/reason", "POST", "/WORKSPACE/reason?regime=rdfs", JSON, none()),
        ("/{}/reason/why", "POST", "/WORKSPACE/reason/why?regime=rdfs&subject=%3Curn%3Aa1%3E&predicate=%3Curn%3Aval%3E&object=1", JSON, none()),
        ("/{}/check", "POST", "/WORKSPACE/check", JSON, "{\"path\":\"pipeline.yaml\",\"text\":\"⟦aliases⟧\"}".into()),
        ("/{}/check", "POST", "/WORKSPACE/check", JSON, "{\"path\":\"shapes/a.ttl\",\"text\":\"<urn:a> <urn:b> ⟦open⟧\"}".into()),
        ("/{}/tests", "POST", "/WORKSPACE/tests", JSON, none()),
        ("/{}/pipeline", "POST", "/WORKSPACE/pipeline", JSON, none()),
        ("/{}/pipeline/export", "GET", "/WORKSPACE/pipeline/export", JSON, none()),
        ("/{}/pipeline/blame", "GET", "/WORKSPACE/pipeline/blame", JSON, none()),
        ("/{}/pipeline/{}/complete", "POST", "/WORKSPACE/pipeline/1/complete", JSON, none()),
        ("/{}/{}", "POST", "/WORKSPACE/query", QUERY, COSTLY_COUNT.into()),
        ("/{}/pipeline/{}/{}", "GET", "/WORKSPACE/pipeline/1/query", QUERY, none()),
    ] {
        let route: &'static str = routes_in_workspaces()
            .iter()
            .find(|r| r.strip_prefix("/$/workspaces") == Some(route))
            .unwrap_or_else(|| panic!("no route {route}"));
        all.push((route, method, format!("/$/workspaces{rest}"), content_type, body));
    }
    all
}

fn routes_in_workspaces() -> &'static [String] {
    static ROUTES: LazyLock<Vec<String>> = LazyLock::new(tripletrail_server::routes::routes);
    &ROUTES
}

/// Bodies sent to every route, whatever it reads: nested deeply, and long.
const BODIES: [(&str, &str); 6] = [
    (TURTLE, "nested turtle"),
    (JSON, "nested json"),
    (QUERY, "nested query"),
    (TURTLE, "long turtle"),
    (JSON, "long json"),
    (FORM, "long form"),
];

/// Bodies for each format of RDF: nested, and long.
const RDF: [(&str, &str, &str); 10] = [
    ("text/turtle", "nested turtle", "long turtle"),
    ("application/trig", "nested turtle", "long turtle"),
    ("text/n3", "nested turtle", "long turtle"),
    ("application/n-triples", "nested turtle", "long triples"),
    ("application/n-quads", "nested turtle", "long triples"),
    ("application/ld+json", "nested jsonld", "long jsonld"),
    ("application/rdf+xml", "nested xml", "long xml"),
    ("application/trix", "nested trix", "long trix"),
    ("application/rdf+json", "nested rdf/json", "long rdf/json"),
    (
        "application/x-binary-rdf",
        "nested binary rdf",
        "long binary rdf",
    ),
];
const RESULT_FORMATS: [&str; 17] = [
    "json", "xml", "csv", "tsv", "text", "thrift", "protobuf", "parquet", "turtle", "trig", "nt",
    "nq", "rdfxml", "jsonld", "rdfjson", "trix", "brf",
];

fn bodies() -> BTreeMap<&'static str, String> {
    let nested = |open: &str, middle: &str, close: &str, n: usize| {
        format!("{}{middle}{}", open.repeat(n), close.repeat(n))
    };
    let many = |n: usize, each: &dyn Fn(usize) -> String| (0..n).map(each).collect::<String>();
    BTreeMap::from([
        (
            "nested turtle",
            format!("<urn:a> <urn:b> {} .", nested("(", "1", ")", 1_000_000)),
        ),
        ("nested json", nested("[", "", "]", 2_000_000)),
        (
            "nested query",
            format!(
                "SELECT * {{ FILTER({}) }}",
                nested("(", "1", ")", 1_000_000)
            ),
        ),
        ("nested jsonld", nested("{\"urn:p\":", "1", "}", 500_000)),
        (
            "nested xml",
            format!(
                "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:e=\"urn:e:\">{}</rdf:RDF>",
                nested("<e:A><e:p>", "", "</e:p></e:A>", 200_000)
            ),
        ),
        (
            "nested rdf/json",
            format!(
                "{{\"urn:a\":{{\"urn:p\":[{}]}}}}",
                nested(
                    "{\"type\":\"triple\",\"value\":{\"subject\":{\"type\":\"uri\",\"value\":\"urn:a\"},\
                     \"predicate\":{\"type\":\"uri\",\"value\":\"urn:p\"},\"object\":",
                    "{\"type\":\"uri\",\"value\":\"urn:o\"}",
                    "}}",
                    50_000
                )
            ),
        ),
        (
            "long rdf/json",
            format!(
                "{{{}\"urn:a\":{{}}}}",
                many(200_000, &|i| format!(
                    "\"urn:n{i}\":{{\"urn:p\":[{{\"type\":\"literal\",\"value\":\"{i}\"}}]}},"
                ))
            ),
        ),
        // Binary RDF whose lengths and ids are below 128 is text as well.
        (
            "nested binary rdf",
            format!(
                "BRDF\0\0\0\x02\x05UTF-8\x03\x01\x01\x05urn:a\x01\x06\x01\x06\x01{}\x06\x01\0\x7f",
                "\x07\x06\x01\x06\x01".repeat(500_000)
            ),
        ),
        (
            "long binary rdf",
            format!(
                "BRDF\0\0\0\x02\x05UTF-8\x03\x01\x01\x05urn:p{}\x7f",
                many(300_000, &|i| format!(
                    "\x01\x01\x0burn:n{i:06}\x06\x01\x03\x06{i:06}\0"
                ))
            ),
        ),
        ("nested trix", nested("<a>", "", "</a>", 1_000_000)),
        (
            "long turtle",
            many(300_000, &|i| format!("<urn:n{i}> <urn:p> {i} .\n")),
        ),
        (
            "long triples",
            many(300_000, &|i| format!("<urn:n{i}> <urn:p> \"{i}\" .\n")),
        ),
        (
            "long json",
            format!("[{}0]", many(1_500_000, &|i| format!("{i},"))),
        ),
        (
            "long jsonld",
            format!(
                "[{}{{}}]",
                many(200_000, &|i| format!(
                    "{{\"@id\":\"urn:n{i}\",\"urn:p\":{i}}},"
                ))
            ),
        ),
        (
            "long xml",
            format!(
                "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:e=\"urn:e:\">{}</rdf:RDF>",
                many(150_000, &|i| format!(
                    "<e:A rdf:about=\"urn:n{i}\"><e:p>{i}</e:p></e:A>"
                ))
            ),
        ),
        (
            "long trix",
            format!(
                "<TriX xmlns=\"http://www.w3.org/2004/03/trix/trix-1/\"><graph>{}</graph></TriX>",
                many(120_000, &|i| format!(
                    "<triple><uri>urn:n{i}</uri><uri>urn:p</uri><uri>urn:o</uri></triple>"
                ))
            ),
        ),
        ("long form", many(1_000_000, &|i| format!("a{i}=1&"))),
        (
            "csv",
            format!("id,x\n{}", many(800_000, &|i| format!("{i},{i}\n"))),
        ),
        ("open", "(".repeat(1_000_000)),
        (
            "aliases",
            format!(
                "a0: &a0 [x,x,x,x,x,x,x,x,x,x]\\n{}",
                many(9, &|i| format!(
                    "a{}: &a{} [{}]\\n",
                    i + 1,
                    i + 1,
                    vec![format!("*a{i}"); 10].join(",")
                ))
            ),
        ),
    ])
}

/// `text` as the value of a query parameter.
fn percent(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn routes() -> Vec<Probe> {
    let known = tripletrail_server::routes::routes();
    let asked = asked_of_routes();
    let missing: Vec<&String> = known
        .iter()
        .filter(|r| !asked.iter().any(|a| a.0 == *r) && !NO_INPUT.iter().any(|(n, _)| n == r))
        .collect();
    assert!(
        missing.is_empty(),
        "routes without an input here: {missing:?}. Give each a request that is heavy for it, or say \
         why there is none in NO_INPUT"
    );
    let mut probes = Vec::new();
    let mut add = |entry: String, method, path: &str, content_type, body: String| {
        let input: String = format!("{method} {path} {content_type} {body}")
            .chars()
            .take(160)
            .collect();
        probes.push(Probe {
            entry,
            input,
            columns: &[],
            method,
            path: path.to_owned(),
            content_type,
            body,
        });
    };
    for (route, method, path, content_type, body) in &asked {
        add(
            format!("route {route}"),
            method,
            path,
            content_type,
            body.clone(),
        );
    }
    let mut paths = BTreeSet::new();
    for (route, _, path, _, _) in &asked {
        // Without what it was asked: the body has it.
        let path = path.split("?query=").next().unwrap();
        if paths.insert(path) {
            for (content_type, body) in BODIES {
                add(
                    format!("route {route}"),
                    "POST",
                    path,
                    content_type,
                    format!("⟦{body}⟧"),
                );
            }
        }
    }
    for (content_type, nested, long) in RDF {
        for body in [nested, long] {
            for path in [
                "/ds/data?graph=urn:new",
                "/ds/shacl",
                "/repositories/ds/statements",
            ] {
                add(
                    format!("route format {content_type}"),
                    "POST",
                    path,
                    content_type,
                    format!("⟦{body}⟧"),
                );
            }
        }
    }
    let graph = "CONSTRUCT { ?a <urn:z> ?b } { ?a <urn:val> ?x . ?b <urn:val> ?y }";
    for format in RESULT_FORMATS {
        for query in [COSTLY_ROWS, graph] {
            let path = format!("/ds/query?format={format}&query={}", percent(query));
            add(
                format!("route results {format}"),
                "GET",
                &path,
                "text/plain",
                String::new(),
            );
        }
        let path = format!("/ds/data?format={format}");
        add(
            format!("route results {format}"),
            "GET",
            &path,
            "text/plain",
            String::new(),
        );
    }
    probes
}

// ---- The tests.

fn all_probes() -> Vec<Probe> {
    let mut all = functions();
    all.extend(aggregates());
    all.extend(routing());
    all.extend(geometry_services());
    all.extend(windows_and_paths());
    all.extend(calls_together());
    all.extend(routes());
    all
}

#[test]
#[ignore = "takes half an hour, with a release build"]
fn everything_keeps_to_the_limits() {
    run(all_probes(), true);
}

/// Two inputs of each kind. That every function, service, route and format has one is seen while
/// they are listed: a name without any fails here too.
#[test]
fn a_few_of_each_kind_keep_to_the_limits() {
    let all = all_probes();
    let entries: BTreeSet<&str> = all.iter().map(|p| p.entry.as_str()).collect();
    let listed = routing_functions()
        .into_iter()
        .map(|n| format!("routing {n}"));
    let listed = listed.chain(
        geometry_functions()
            .into_iter()
            .map(|n| format!("service {n}")),
    );
    let listed = listed.chain(
        window_functions()
            .into_iter()
            .map(|n| format!("window win:{n}")),
    );
    let missing: Vec<String> = listed.filter(|n| !entries.contains(n.as_str())).collect();
    assert!(missing.is_empty(), "no input here for {missing:?}");
    run(
        all.into_iter()
            .filter(|p| {
                let of =
                    |(entry, input): &(&str, &str)| p.entry == *entry && p.input.starts_with(input);
                SHORT.iter().any(of)
            })
            .collect(),
        true,
    );
}

/// The server's formats of RDF and of results are in [`RDF`] and [`RESULT_FORMATS`]: those that
/// its service description names, and its own.
#[test]
fn every_format_of_the_server_is_asked() {
    use tripletrail_server::rdf_formats::Format;
    // By their name in http://www.w3.org/ns/formats/: the `Content-Type` and the `?format=`.
    let named = [
        ("SPARQL_Results_JSON", None, "json"),
        ("SPARQL_Results_XML", None, "xml"),
        ("SPARQL_Results_CSV", None, "csv"),
        ("SPARQL_Results_TSV", None, "tsv"),
        ("Turtle", Some("text/turtle"), "turtle"),
        ("N-Triples", Some("application/n-triples"), "nt"),
        ("N-Quads", Some("application/n-quads"), "nq"),
        ("TriG", Some("application/trig"), "trig"),
        ("RDF_XML", Some("application/rdf+xml"), "rdfxml"),
        // Written as Turtle.
        ("N3", Some("text/n3"), "turtle"),
        ("JSON-LD", Some("application/ld+json"), "jsonld"),
    ];
    // One more format here does not compile until it has its line.
    let own = |format: Format| match format {
        // In the service description.
        Format::Rdf(_) => None,
        Format::RdfJson => Some((Some("application/rdf+json"), "rdfjson")),
        Format::TriX => Some((Some("application/trix"), "trix")),
        // Read from bytes, which the bodies here are not.
        Format::Thrift => Some((None, "thrift")),
        Format::Protobuf => Some((None, "protobuf")),
        Format::BinaryRdf => Some((Some("application/x-binary-rdf"), "brf")),
    };
    let dir = tripletrail_testdir::tempdir("heavy-formats");
    let data = dir.join("data.nq");
    std::fs::write(&data, "<urn:a> <urn:p> <urn:b> .\n").unwrap();
    let server = Heavy::start(&data);
    let described = ureq::get(&format!("{}/ds", server.started.base()))
        .set("Accept", "application/n-triples")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    let mut formats: Vec<(Option<&str>, &str)> = [
        Format::RdfJson,
        Format::TriX,
        Format::Thrift,
        Format::Protobuf,
        Format::BinaryRdf,
    ]
    .into_iter()
    .filter_map(own)
    .collect();
    let mut found = 0;
    for line in described.lines().filter(|l| {
        l.contains("sparql-service-description#resultFormat>")
            || l.contains("sparql-service-description#inputFormat>")
    }) {
        let name = line.rsplit('/').next().unwrap();
        let name = name.trim_end_matches([' ', '.', '>']);
        let known = named.iter().find(|n| n.0 == name);
        let (_, body, results) = known.unwrap_or_else(|| panic!("no input here for {name}"));
        formats.push((*body, results));
        found += 1;
    }
    assert!(found >= 18, "{described}");
    for (body, results) in formats {
        assert!(
            body.is_none_or(|b| RDF.iter().any(|r| r.0 == b)),
            "{body:?}"
        );
        assert!(RESULT_FORMATS.contains(&results), "{results}");
    }
}

/// What a pull request asks: an entry, and how its input starts.
const SHORT: &[(&str, &str)] = &[
    ("function st:ST_Buffer", "L1"),
    ("function geof:sfIntersects", "K1"),
    ("aggregate GROUP_CONCAT", "CONCAT"),
    ("aggregate st:ST_Union", "st:ST_Buffer"),
    (
        "routing pgr:pgr_dijkstra",
        "pgr:directed false ; pgr:start_vid ?s ; pgr:end_vid ?t",
    ),
    (
        "routing pgr:pgr_KSP",
        "pgr:directed false ; pgr:start_vid <urn:v0_0> ; pgr:end_vid <urn:v59_59> ; pgr:K",
    ),
    ("service st:ST_ClusterDBSCAN", "st:eps"),
    ("service st:ST_Subdivide", "st:max_vertices"),
    ("window win:rank", "?r  { SELECT ?a ?x { ?a <urn:val> ?x . "),
    ("path simple", ""),
    (
        "route /{}/query",
        "POST /ds/query application/sparql-query SELECT",
    ),
    ("route /{}/shacl", "POST /ds/shacl text/turtle @prefix"),
    ("route format text/turtle", ""),
    ("route results json", ""),
];
