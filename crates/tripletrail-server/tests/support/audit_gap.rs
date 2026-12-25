//! An audit log that cannot be written for a while (enterprise #255): the entries lost are
//! counted and told by the metric, the next line and `tripletrail audit verify`; with
//! `--audit-required`, changes are refused meanwhile and reads go on.
//!
//! The log's disk is filled when `TRIPLETRAIL_TEST_SMALL_DIR` names a small file system (such as
//! a tmpfs of 8 MiB); without it the server's file size limit is set to the log's size, which
//! fails its writes the same way.

use std::io::Write as _;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_tripletrail");

struct Running {
    child: Child,
    base: String,
    log: PathBuf,
    /// On a small file system: the file that fills it.
    filler: Option<PathBuf>,
    small: Option<PathBuf>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(small) = &self.small {
            let _ = std::fs::remove_dir_all(small);
        }
    }
}

impl Running {
    fn start(name: &str, dir: &Path, options: &[&str]) -> Self {
        let small = std::env::var_os("TRIPLETRAIL_TEST_SMALL_DIR")
            .map(|d| PathBuf::from(d).join(format!("{name}-{}", std::process::id())));
        let place = small.clone().unwrap_or_else(|| dir.to_owned());
        std::fs::create_dir_all(&place).unwrap();
        let log = place.join("audit.jsonl");
        // A log that is running needs no licence.
        drop(tripletrail_enterprise::audit::Log::open(&log).unwrap());
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        // A write over the size limit is an error then, and does not end the server.
        let child = Command::new("sh")
            .args(["-c", "trap '' XFSZ; exec \"$0\" \"$@\"", BIN])
            .args(["serve", "--dataset", "d", "--admin-token", "t"])
            .args(["--update-token", "t", "--bind"])
            .arg(format!("127.0.0.1:{port}"))
            .arg("--audit-log")
            .arg(&log)
            .args(options)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let running = Self {
            child,
            base: format!("http://127.0.0.1:{port}"),
            log,
            filler: small.as_ref().map(|s| s.join("filler")),
            small,
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        while running.count().is_none() {
            assert!(Instant::now() < deadline, "the server did not start");
            std::thread::sleep(Duration::from_millis(50));
        }
        running
    }

    /// The log cannot grow from here on.
    fn fill(&self) {
        let Some(filler) = &self.filler else {
            return self.size_limit(&std::fs::metadata(&self.log).unwrap().len().to_string());
        };
        let mut file = std::fs::File::create(filler).unwrap();
        for size in [1 << 20, 1] {
            let chunk = vec![0u8; size];
            while file.write_all(&chunk).is_ok() {}
        }
    }

    fn free(&self) {
        match &self.filler {
            Some(filler) => std::fs::remove_file(filler).unwrap(),
            None => self.size_limit("unlimited"),
        }
    }

    fn size_limit(&self, soft: &str) {
        let set = Command::new("prlimit")
            .args(["--pid", &self.child.id().to_string()])
            .arg(format!("--fsize={soft}:"))
            .status()
            .unwrap();
        assert!(set.success());
    }

    fn send(&self, method: &str, path: &str, body: &str) -> u16 {
        let sent = ureq::request(method, &format!("{}{path}", self.base))
            .set("Authorization", "Bearer t")
            .set("Content-Type", "application/sparql-update")
            .send_string(body);
        match sent {
            Ok(r) => r.status(),
            Err(e) => e.into_response().expect("an answer").status(),
        }
    }

    fn write(&self, n: usize) -> u16 {
        self.send(
            "POST",
            "/d/update",
            &format!("INSERT DATA {{ <urn:s> <urn:p> {n} }}"),
        )
    }

    fn count(&self) -> Option<usize> {
        let csv = ureq::get(&format!("{}/d/query", self.base))
            .query("query", "SELECT (COUNT(*) AS ?n) { ?s ?p ?o }")
            .set("Accept", "text/csv")
            .call()
            .ok()?
            .into_string()
            .ok()?;
        csv.lines().nth(1)?.trim().parse().ok()
    }

    fn metric(&self, name: &str) -> u64 {
        let text = self.get("/$/metrics");
        let line = text.lines().find(|l| l.starts_with(&format!("{name} ")));
        let line = line.unwrap_or_else(|| panic!("no {name}:\n{text}"));
        line.rsplit(' ').next().unwrap().parse().unwrap()
    }

    fn get(&self, path: &str) -> String {
        ureq::get(&format!("{}{path}", self.base))
            .set("Authorization", "Bearer t")
            .call()
            .unwrap()
            .into_string()
            .unwrap()
    }

    fn audit(&self, command: &str) -> (Option<i32>, String) {
        let Output { status, stdout, .. } = Command::new(BIN)
            .args(["audit", command])
            .arg(&self.log)
            .output()
            .unwrap();
        (status.code(), String::from_utf8(stdout).unwrap())
    }
}

#[test]
fn entries_that_could_not_be_written_are_told() {
    let dir = tripletrail_testdir::tempdir("audit-gap");
    let server = Running::start("audit-gap", &dir, &[]);
    assert_eq!(server.write(0), 200);
    server.fill();
    for n in 1..=40 {
        assert_eq!(server.write(n), 200);
    }
    let lost = server.metric("tripletrail_audit_log_failures_total");
    // On a small disk the last block of the log had room for some.
    assert!(lost > 0 && lost <= 40, "{lost} lost");
    assert_eq!(server.metric("tripletrail_audit_log_writable"), 0);
    let info: serde_json::Value = serde_json::from_str(&server.get("/$/server")).unwrap();
    assert_eq!(
        info["auditLog"],
        serde_json::json!({"required": false, "writable": false, "lost": lost})
    );
    server.free();
    assert_eq!(server.write(41), 200);
    assert_eq!(server.metric("tripletrail_audit_log_writable"), 1);
    let (code, text) = server.audit("verify");
    assert_eq!(code, Some(3), "{text}");
    assert!(
        text.contains(&format!("{lost} entries are missing before it, between")),
        "{text}"
    );
    assert!(text.contains("The chain is whole."), "{text}");
    let (code, text) = server.audit("report");
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(&format!("{lost} entries could not be written")),
        "{text}"
    );
}

#[test]
fn a_required_audit_log_refuses_changes_it_cannot_record() {
    let dir = tripletrail_testdir::tempdir("audit-required");
    let server = Running::start("audit-required", &dir, &["--audit-required"]);
    assert_eq!(server.write(0), 200);
    server.fill();
    // Changes go on while there is room for their lines, at most a few in the last block.
    let mut done = 1;
    while server.write(done) == 200 {
        done += 1;
        assert!(done < 40, "changes went on");
    }
    for (method, path) in [
        ("POST", "/d/update"),
        ("DELETE", "/d/data?default"),
        ("POST", "/$/datasets?dbName=more&dbType=mem"),
        ("DELETE", "/$/datasets/d"),
        ("POST", "/$/compact/d"),
    ] {
        let status = server.send(method, path, "CLEAR ALL");
        assert_eq!(status, 503, "{method} {path}");
    }
    // Reads go on, and nothing was changed.
    assert_eq!(server.count(), Some(done));
    assert_eq!(server.send("POST", "/$/validate/query", ""), 400);
    server.free();
    let deadline = Instant::now() + Duration::from_secs(20);
    while server.write(done) != 200 {
        assert!(Instant::now() < deadline, "changes did not go on");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(server.count(), Some(done + 1));
    // Every change made has its line: on a disk that is full, the reserve gave it room.
    let changes = std::fs::read_to_string(&server.log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .filter(|l| l["event"] == "update" && l["outcome"] == "done")
        .count();
    let (code, text) = server.audit("verify");
    if server.small.is_some() {
        assert_eq!(changes, done + 1);
        assert_eq!(code, Some(0), "{text}");
    } else {
        // The size limit holds for the log itself: the one change under way is told as lost.
        assert_eq!(changes, done);
        assert_eq!(code, Some(3), "{text}");
    }
}
