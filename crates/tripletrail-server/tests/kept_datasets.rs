//! Datasets and aliases made through the admin API come back after a restart (#1570): they
//! are kept in `<location>/.datasets.json`, and the start flags win over the file.

#[path = "support/listening.rs"]
mod listening;

use serde_json::Value;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN: &str = "kept-secret";

struct Serving {
    child: Child,
    base: String,
    lines: std::sync::mpsc::Receiver<String>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

impl Serving {
    fn admin(&self, method: &str, path: &str) -> ureq::Request {
        ureq::request(method, &format!("{}{path}", self.base))
            .set("Authorization", &format!("Bearer {TOKEN}"))
    }

    fn post(&self, path: &str, params: &[(&str, &str)]) -> Value {
        let mut r = self.admin("POST", path);
        for (k, v) in params {
            r = r.query(k, v);
        }
        let r = r
            .call()
            .unwrap_or_else(|e| panic!("POST {path} {params:?}: {e}"));
        serde_json::from_str(&r.into_string().unwrap()).unwrap()
    }

    fn get(&self, path: &str) -> Value {
        let r = self.admin("GET", path).call().unwrap();
        serde_json::from_str(&r.into_string().unwrap()).unwrap()
    }

    fn update(&self, ds: &str, update: &str) {
        self.admin("POST", &format!("/{ds}/update"))
            .set("Content-Type", "application/sparql-update")
            .send_string(update)
            .unwrap();
    }

    fn count(&self, ds: &str, pattern: &str) -> u64 {
        let r = self
            .admin("GET", &format!("/{ds}/query"))
            .query(
                "query",
                &format!("SELECT (COUNT(*) AS ?n) WHERE {{ {pattern} }}"),
            )
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap();
        let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        v["results"]["bindings"][0]["n"]["value"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    }

    /// The served names: `name` for a dataset, `name -> target` for an alias.
    fn names(&self) -> Vec<String> {
        let list = self.get("/$/datasets");
        let mut names: Vec<String> = list["datasets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                let name = d["ds.name"].as_str().unwrap().trim_start_matches('/');
                match d["target"].as_str() {
                    Some(t) => format!("{name} -> {t}"),
                    None => name.to_owned(),
                }
            })
            .collect();
        names.sort();
        names
    }

    /// The standard error said so far.
    fn said(&self) -> String {
        self.lines.try_iter().collect::<Vec<_>>().join("\n")
    }
}

fn serve(location: &Path, flags: &[&str]) -> Serving {
    let started = listening::spawn(
        Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .args(["serve", "--bind", "127.0.0.1:0", "--no-warm-up"])
            .arg("--location")
            .arg(location)
            .args(["--admin-token", TOKEN])
            .args(flags)
            .stdout(Stdio::null()),
    );
    let base = started.base();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ureq::get(&format!("{base}/$/ready"))
        .call()
        .is_ok_and(|r| r.status() == 200)
    {
        assert!(
            Instant::now() < deadline,
            "the server did not get ready: {}",
            started.lines.try_iter().collect::<Vec<_>>().join("\n")
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Serving {
        child: started.child,
        base,
        lines: started.lines,
    }
}

#[test]
fn datasets_and_aliases_made_through_the_admin_api_come_back_after_a_restart() {
    let dir = tripletrail_testdir::tempdir("kept-datasets");
    let location = dir.join("data");
    let elsewhere = dir.join("elsewhere");
    let s = serve(&location, &["--dataset", "base"]);

    // Two releases of a network, the second keeping its RDFS entailment, and an alias.
    let made = s.post("/$/datasets", &[("name", "net-1"), ("type", "disk")]);
    assert_eq!(made["kept"], true);
    s.update("net-1", "INSERT DATA { <http://ex/a> a <http://ex/Track> }");
    s.post(
        "/$/datasets",
        &[
            ("name", "net-2"),
            ("type", "disk"),
            ("unionDefaultGraph", "true"),
            ("entailment", "rdfs"),
        ],
    );
    s.update(
        "net-2",
        "INSERT DATA { <http://ex/Track> <http://www.w3.org/2000/01/rdf-schema#subClassOf> <http://ex/Asset> . \
         <http://ex/b> a <http://ex/Track> . <http://ex/c> a <http://ex/Track> }",
    );
    let inferred = s.count("net-2", "GRAPH <urn:tripletrail:inferred> { ?s ?p ?o }");
    assert!(inferred > 0);
    s.post("/$/datasets", &[("name", "net"), ("alias-of", "net-1")]);
    s.post("/$/datasets/net/swap", &[("to", "net-2")]);
    // A directory attached from elsewhere, an alias of a start dataset, one dataset that is
    // removed again, and one in memory, which can't come back.
    s.post(
        "/$/datasets",
        &[("name", "ext"), ("location", elsewhere.to_str().unwrap())],
    );
    s.post("/$/datasets", &[("name", "b"), ("alias-of", "base")]);
    s.post("/$/datasets", &[("name", "gone"), ("type", "disk")]);
    s.admin("DELETE", "/$/datasets/gone").call().unwrap();
    let mem = s.post("/$/datasets", &[("name", "mem")]);
    assert_eq!(mem["kept"], false);
    assert!(mem["keptNote"].as_str().unwrap().contains("in memory"));
    let before = s.names();
    assert_eq!(
        before,
        [
            "b -> base",
            "base",
            "ext",
            "mem",
            "net -> net-2",
            "net-1",
            "net-2"
        ]
    );
    let file = std::fs::read_to_string(location.join(".datasets.json")).unwrap();
    assert!(file.contains("\"writtenBy\""), "{file}");
    drop(s);

    // The same start flags, with an --alias that the swap since replaced: the swap stands.
    let s = serve(&location, &["--dataset", "base", "--alias", "net=net-1"]);
    assert_eq!(
        s.names(),
        ["b -> base", "base", "ext", "net -> net-2", "net-1", "net-2"]
    );
    let net = s.get("/$/datasets/net");
    assert_eq!(net["previous"], "net-1");
    assert_eq!(s.count("net", "?s a <http://ex/Track>"), 2);
    let d = s.get("/$/datasets/net-2");
    assert_eq!(d["unionDefaultGraph"], true, "{d}");
    // The entailment is kept again, in the same graph, without duplicates or a 409.
    assert_eq!(
        s.count("net-2", "GRAPH <urn:tripletrail:inferred> { ?s ?p ?o }"),
        inferred
    );
    s.update("net-2", "INSERT DATA { <http://ex/d> a <http://ex/Track> }");
    assert!(
        s.count("net-2", "GRAPH <urn:tripletrail:inferred> { ?s ?p ?o }") > inferred,
        "the entailment follows writes again"
    );
    let said = s.said();
    assert!(said.contains("kept net -> net-2"), "{said}");
    drop(s);

    // A start flag that names a recorded dataset wins; a recorded dataset whose directory is
    // gone is left out with a warning, and so is an alias to it, without failing the start.
    std::fs::remove_dir_all(location.join("net-1")).unwrap();
    let s = serve(
        &location,
        &[
            "--dataset",
            "base",
            "--attach",
            &format!("ext={}:ro", elsewhere.display()),
        ],
    );
    assert_eq!(s.get("/$/datasets/ext")["mode"], "read-only");
    let names = s.names();
    assert!(names.contains(&"net-2".to_owned()), "{names:?}");
    assert!(!names.iter().any(|n| n == "net-1"), "{names:?}");
    let said = s.said();
    assert!(said.contains("dataset net-1 is not served"), "{said}");
    assert!(
        said.contains("dataset ext comes from the start flags"),
        "{said}"
    );
}

#[test]
fn a_server_without_a_location_says_an_attached_dataset_is_not_kept() {
    let dir = tripletrail_testdir::tempdir("kept-none");
    let started = listening::spawn(
        Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .args(["serve", "--bind", "127.0.0.1:0", "--no-warm-up"])
            .args(["--admin-token", TOKEN, "--dataset", "ds"])
            .stdout(Stdio::null()),
    );
    let s = Serving {
        base: started.base(),
        child: started.child,
        lines: started.lines,
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ureq::get(&format!("{}/$/ready", s.base))
        .call()
        .is_ok_and(|r| r.status() == 200)
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let made = s.post(
        "/$/datasets",
        &[("name", "x"), ("location", dir.join("x").to_str().unwrap())],
    );
    assert_eq!(made["kept"], false);
    assert!(
        made["keptNote"].as_str().unwrap().contains("no --location"),
        "{made}"
    );
}

#[test]
fn a_file_this_release_cannot_read_stops_the_start() {
    let dir = tripletrail_testdir::tempdir("kept-later");
    let location = dir.join("data");
    std::fs::create_dir_all(&location).unwrap();
    std::fs::write(
        location.join(".datasets.json"),
        r#"{"version": 2, "writtenBy": "TripleTrail 9.0.0", "datasets": []}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .args(["serve", "--bind", "127.0.0.1:0", "--no-warm-up"])
        .arg("--location")
        .arg(&location)
        .args(["--dataset", "ds"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("written by TripleTrail 9.0.0"), "{said}");
}
