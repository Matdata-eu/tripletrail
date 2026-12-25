//! Members of a failover cluster as processes, each started again and again with the command it
//! was first started with, whatever it was elected in between (#2015): with `--dataset` on the
//! first member only (the Docker Compose example of the guide's chapter 14), and on every
//! member (the Helm chart).
//!
//! The lease is in a stand-in for the Kubernetes API that keeps one `Lease` in memory, so the
//! tests need no etcd.
#![cfg(all(feature = "replication", unix))]

#[path = "support/listening.rs"]
mod listening;

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOKEN: &str = "s3cret";

/// The API server's `Lease`, and how often it was written.
type Stored = Arc<Mutex<(Option<Value>, u64)>>;

/// Serves `GET`, `POST` and `PUT` of one `Lease`, each write a compare-and-swap on its
/// `resourceVersion`; gives the API's URL.
fn lease_api() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let stored = Stored::default();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let stored = Arc::clone(&stored);
            std::thread::spawn(move || answer(stream, &stored));
        }
    });
    url
}

fn answer(stream: TcpStream, stored: &Stored) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let method = line.split(' ').next()?.to_owned();
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).ok()?;
        let header = line.trim().to_ascii_lowercase();
        if header.is_empty() {
            break;
        }
        if let Some(n) = header.strip_prefix("content-length:") {
            length = n.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let (status, value) = {
        let mut stored = stored.lock().unwrap();
        let version = |l: &Value| l["metadata"]["resourceVersion"].clone();
        let sent = serde_json::from_slice::<Value>(&body).ok();
        let free = match (method.as_str(), &stored.0, &sent) {
            ("POST", None, Some(_)) => true,
            ("PUT", Some(kept), Some(sent)) => version(kept) == version(sent),
            _ => false,
        };
        if let Some(mut lease) = sent.filter(|_| free) {
            stored.1 += 1;
            lease["metadata"]["resourceVersion"] = json!(stored.1.to_string());
            stored.0 = Some(lease.clone());
            (if method == "POST" { 201 } else { 200 }, lease)
        } else if method != "GET" {
            (409, json!({ "message": "conflict" }))
        } else if let Some(lease) = &stored.0 {
            (200, lease.clone())
        } else {
            (404, json!({ "message": "not found" }))
        }
    };
    let text = value.to_string();
    write!(
        &stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{text}",
        text.len()
    )
    .ok()
}

/// A free port below the ephemeral range (#912), which a member keeps through its restarts.
fn free_port() -> u16 {
    use std::hash::{BuildHasher, RandomState};
    let random = RandomState::new();
    (0u32..1000)
        .map(|attempt| 20_000 + (random.hash_one(attempt) % 12_000) as u16)
        .find(|&port| TcpListener::bind(("127.0.0.1", port)).is_ok())
        .expect("a free port below the ephemeral range")
}

/// Three members, each with the one command it is always started with.
struct Members {
    dir: PathBuf,
    api: String,
    ports: Vec<u16>,
    /// Whether every member has `--dataset`, or only the first.
    all: bool,
    running: Vec<Option<Child>>,
}

impl Drop for Members {
    fn drop(&mut self) {
        for child in self.running.iter_mut().flatten() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Members {
    fn new(dir: &Path, all: bool) -> Self {
        let mut members = Self {
            dir: dir.to_owned(),
            api: lease_api(),
            ports: (0..3).map(|_| free_port()).collect(),
            all,
            running: vec![None, None, None],
        };
        for i in 0..3 {
            members.start(i);
        }
        members
    }

    fn base(&self, i: usize) -> String {
        format!("http://127.0.0.1:{}", self.ports[i])
    }

    /// Starts the `i`th member; panics with what it says when it stops instead.
    fn start(&mut self, i: usize) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
        command
            // Replication is the TripleTrail store's: CI also runs the suites with Oxigraph's.
            .env_remove("TRIPLETRAIL_STORE")
            .arg("serve")
            .args(["--bind", &format!("127.0.0.1:{}", self.ports[i])])
            .arg("--location")
            .arg(self.dir.join(format!("m{i}")))
            .args(["--node-url", &self.base(i)])
            .args(["--follow-token", TOKEN, "--admin-token", TOKEN])
            .args(["--sync-replicas", "1"])
            .args(["--failover", &format!("kubernetes+{}/default", self.api)])
            // Only TripleTrail's own store replicates; CI runs the tests again on the other.
            .env_remove("TRIPLETRAIL_STORE")
            .stdout(Stdio::null());
        for j in (0..3).filter(|j| *j != i) {
            command.args(["--follow", &format!("ds={}/ds", self.base(j))]);
        }
        if self.all || i == 0 {
            command.args(["--dataset", "ds"]);
        }
        self.running[i] = Some(listening::spawn(&mut command).child);
    }

    /// Stops the `i`th member, cleanly or as a crash does.
    fn stop(&mut self, i: usize, crash: bool) {
        let mut child = self.running[i].take().unwrap();
        if crash {
            child.kill().unwrap();
        } else {
            let pid = child.id().to_string();
            assert!(
                Command::new("kill")
                    .arg(&pid)
                    .status()
                    .is_ok_and(|s| s.success())
            );
        }
        child.wait().unwrap();
    }

    fn state(&self, i: usize) -> Value {
        ureq::get(&format!("{}/$/replication/ds", self.base(i)))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .timeout(Duration::from_secs(2))
            .call()
            .ok()
            .and_then(|r| serde_json::from_str(&r.into_string().ok()?).ok())
            .unwrap_or(Value::Null)
    }

    /// The member that holds the lease and takes writes, once there is one.
    fn leader(&self) -> usize {
        self.until("a leader", || {
            (0..3).find(|&i| {
                ureq::get(&format!("{}/$/role/ds", self.base(i)))
                    .timeout(Duration::from_secs(2))
                    .call()
                    .is_ok()
            })
        })
    }

    fn until<T>(&self, what: &str, mut done: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(found) = done() {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "waited 60 s for {what}: {:?}",
                (0..3).map(|i| self.state(i)).collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Writes `n` to the leader, until it answers that a replica holds it too.
    fn write(&self, n: usize) {
        self.until("a write to be acknowledged", || {
            ureq::post(&format!("{}/ds/update", self.base(self.leader())))
                .set("Content-Type", "application/sparql-update")
                .set("Authorization", &format!("Bearer {TOKEN}"))
                .timeout(Duration::from_secs(30))
                .send_string(&format!("INSERT DATA {{ <http://e/s> <http://e/p> {n} }}"))
                .ok()
        });
    }

    /// The numbers the `i`th member holds, in order.
    fn held(&self, i: usize) -> Option<Vec<usize>> {
        let r = ureq::get(&format!("{}/ds/query", self.base(i)))
            .query("query", "SELECT ?n { ?s <http://e/p> ?n } ORDER BY ?n")
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .timeout(Duration::from_secs(2))
            .call()
            .ok()?;
        let v: Value = serde_json::from_str(&r.into_string().ok()?).ok()?;
        v["results"]["bindings"]
            .as_array()?
            .iter()
            .map(|b| b["n"]["value"].as_str()?.parse().ok())
            .collect()
    }
}

/// Stops the leader and starts it again as before, for more rounds than there are members, so
/// that some member is elected twice. Every start succeeds, the member follows the new leader,
/// and every write that was acknowledged is on every member.
fn rounds(test: &str, all: bool) {
    let dir = tripletrail_testdir::tempdir(test);
    let mut members = Members::new(&dir, all);
    let mut elected = Vec::new();
    for round in 0..5 {
        members.write(round);
        let old = members.leader();
        elected.push(old);
        // One crash, which waits for the lease to run out; the others give it back.
        members.stop(old, round == 1);
        members.write(100 + round);
        members.start(old);
        let expected: Vec<usize> = (0..=round).chain(100..=100 + round).collect();
        members.until("every member to hold every write", || {
            (0..3)
                .all(|i| members.held(i).as_ref() == Some(&expected))
                .then_some(())
        });
        assert_eq!(
            members.state(old)["role"],
            "follower",
            "round {round}: {}",
            members.state(old)
        );
    }
    let mut twice = elected.clone();
    twice.sort_unstable();
    twice.dedup();
    assert!(twice.len() < elected.len(), "{elected:?}");
}

#[test]
fn an_elected_member_starts_again_when_one_has_the_dataset() {
    rounds("failover-restart-one", false);
}

#[test]
fn an_elected_member_starts_again_when_all_have_the_dataset() {
    rounds("failover-restart-all", true);
}
