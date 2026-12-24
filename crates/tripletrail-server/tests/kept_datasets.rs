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
    /// The `serve` process, if the test started one (else a server in this process).
    child: Option<Child>,
    base: String,
    lines: std::sync::mpsc::Receiver<String>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            child.kill().ok();
            child.wait().ok();
        }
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

/// The `tripletrail` command, on TripleTrail's store: the admin API makes datasets on it
/// whatever the tests run on (CI runs them again with TRIPLETRAIL_STORE=oxigraph, whose
/// --location needs rocksdb), and the start flags' datasets go with them.
fn tripletrail() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
    command.env_remove("TRIPLETRAIL_STORE");
    command
}

fn serve(location: &Path, flags: &[&str]) -> Serving {
    let started = listening::spawn(
        tripletrail()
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
        child: Some(started.child),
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
        tripletrail()
            .args(["serve", "--bind", "127.0.0.1:0", "--no-warm-up"])
            .args(["--admin-token", TOKEN, "--dataset", "ds"])
            .stdout(Stdio::null()),
    );
    let s = Serving {
        base: started.base(),
        child: Some(started.child),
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
    let out = tripletrail()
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

#[test]
fn a_change_made_before_the_kept_datasets_are_served_keeps_them() {
    use tripletrail_server::{Options, Server};
    let dir = tripletrail_testdir::tempdir("kept-early");
    let location = dir.join("data");
    for name in ["net-1", "net-2"] {
        drop(tripletrail::store::Store::open(location.join(name)).unwrap());
    }
    std::fs::write(
        location.join(".datasets.json"),
        r#"{"version": 1, "datasets": [{"name": "net-1"}, {"name": "net-2"}, {"name": "lost"}],
            "aliases": [{"name": "net", "target": "net-2", "previous": "net-1"}]}"#,
    )
    .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        Vec::<(String, tripletrail::Engine)>::new(),
        Options {
            admin_token: Some(TOKEN.to_owned()),
            location: Some(location.clone()),
            ..Options::default()
        },
    )
    .unwrap();
    let handle = server.handle();
    let s = Serving {
        child: None,
        base: format!("http://{}", server.address()),
        lines: std::sync::mpsc::channel().1,
    };
    server.spawn();
    // A change while the server starts, before the file's datasets are served.
    s.post("/$/datasets", &[("name", "other"), ("type", "disk")]);
    let file = std::fs::read_to_string(location.join(".datasets.json")).unwrap();
    for name in ["\"net-1\"", "\"net-2\"", "\"lost\"", "\"other\"", "\"net\""] {
        assert!(file.contains(name), "{name} kept: {file}");
    }
    assert_eq!(handle.restore_kept().unwrap(), ["net-1", "net-2"]);
    assert_eq!(s.names(), ["net -> net-2", "net-1", "net-2", "other"]);
    // The entry whose directory is missing stays in the file through other changes, until
    // the admin API removes it.
    s.post("/$/datasets/net/swap", &[("to", "net-1")]);
    let file = std::fs::read_to_string(location.join(".datasets.json")).unwrap();
    assert!(file.contains("\"lost\""), "{file}");
    s.admin("DELETE", "/$/datasets/lost").call().unwrap();
    let file = std::fs::read_to_string(location.join(".datasets.json")).unwrap();
    assert!(!file.contains("\"lost\""), "{file}");
    assert!(file.contains("\"other\""), "{file}");
}

/// #1818: a dataset of the start flags that a swap or a `DELETE` removed with its files is not
/// made again, empty, by a restart with the same flags. Making it again on purpose works.
#[test]
fn a_dataset_removed_with_its_files_stays_away_though_the_flags_name_it() {
    let dir = tripletrail_testdir::tempdir("kept-removed");
    let location = dir.join("data");
    let out = dir.join("out");
    let network = dir.join("network.ttl");
    std::fs::write(&network, "<http://ex/a> <http://ex/p> 1 .").unwrap();
    let attach = format!("ext={}", out.display());
    let flags = [
        "--dataset",
        "net-1",
        "--dataset",
        "base",
        "--attach",
        &attach,
        "--alias",
        "net=net-1",
        "--alias",
        "outside=ext",
        "--load",
        network.to_str().unwrap(),
    ];
    let gone = |dir: &Path| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while dir.exists() {
            assert!(Instant::now() < deadline, "{} is there", dir.display());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let s = serve(&location, &flags);
    assert_eq!(s.count("net", "?s ?p ?o"), 1);
    s.post("/$/datasets", &[("name", "net-2"), ("type", "disk")]);
    s.post(
        "/$/datasets/net/swap",
        &[
            ("to", "net-2"),
            ("release", "true"),
            ("delete-files", "true"),
        ],
    );
    gone(&location.join("net-1"));
    s.admin("DELETE", "/$/datasets/ext?delete-files=true&force=true")
        .call()
        .unwrap();
    gone(&out);
    // One that no flag names is not remembered.
    s.post("/$/datasets", &[("name", "other"), ("type", "disk")]);
    s.admin("DELETE", "/$/datasets/other?delete-files=true")
        .call()
        .unwrap();
    drop(s);

    let file = std::fs::read_to_string(location.join(".datasets.json")).unwrap();
    let file: Value = serde_json::from_str(&file).unwrap();
    assert_eq!(file["removed"], serde_json::json!(["ext", "net-1"]));
    // Twice: a start keeps what the file remembers, also after another change.
    for _ in 0..2 {
        let s = serve(&location, &flags);
        assert_eq!(s.names(), ["base", "net -> net-2", "net-2"]);
        // --load was for net-1: it does not go to the dataset after it.
        assert_eq!(s.count("base", "?s ?p ?o"), 0);
        for name in ["net-1", "ext", "outside"] {
            let r = s.admin("GET", &format!("/{name}/query?query=ASK%7B%7D"));
            assert!(
                matches!(r.call(), Err(ureq::Error::Status(404, _))),
                "{name}"
            );
        }
        s.post("/$/datasets", &[("name", "b"), ("alias-of", "base")]);
        s.admin("DELETE", "/$/datasets/b").call().unwrap();
        let said = s.said();
        for line in [
            "dataset net-1 is not served: a start flag names it, but it was removed",
            "dataset ext is not served",
            "--alias net=net-1: kept net -> net-2",
            "--alias outside=ext: not set: ext was removed",
        ] {
            assert!(said.contains(line), "{line}: {said}");
        }
        assert!(!location.join("net-1").exists() && !out.exists());
    }

    // Made again on purpose: served, and still there after a restart.
    let s = serve(&location, &flags);
    s.post("/$/datasets", &[("name", "net-1"), ("type", "disk")]);
    s.update("net-1", "INSERT DATA { <http://ex/a> <http://ex/p> 1, 2 }");
    drop(s);
    // And one that something else made anew, such as `tripletrail load`.
    let loaded = tripletrail()
        .args(["load", "--location"])
        .arg(&dir)
        .args(["--dataset", "out"])
        .arg(&network)
        .output()
        .unwrap();
    assert!(loaded.status.success(), "{loaded:?}");
    let flags = &flags[..flags.len() - 2];
    let s = serve(&location, flags);
    assert_eq!(
        s.names(),
        [
            "base",
            "ext",
            "net -> net-2",
            "net-1",
            "net-2",
            "outside -> ext"
        ]
    );
    assert_eq!(s.count("net-1", "?s ?p ?o"), 2);
    assert_eq!(s.count("ext", "?s ?p ?o"), 1);
}

/// A name that the start flags or the file give is not free while its dataset is still being
/// opened (#1580): whatever took it would hide the dataset, and the file would forget it.
#[test]
fn nothing_takes_the_name_of_a_dataset_that_is_still_being_opened() {
    use tripletrail_server::{Mode, Options, Server, open_dataset};
    for from_a_flag in [false, true] {
        let dir = tripletrail_testdir::tempdir("kept-opening");
        let location = dir.join("data");
        let open = |name: &str| open_dataset(&location.join(name), Mode::ReadWrite).unwrap();
        for name in ["ds", "other"] {
            open(name)
                .update("INSERT DATA { <http://ex/a> <http://ex/p> 1, 2, 3 }")
                .unwrap();
        }
        let file = location.join(".datasets.json");
        if !from_a_flag {
            std::fs::write(
                &file,
                r#"{"version": 1, "datasets": [{"name": "ds"}, {"name": "lost"}],
                    "aliases": [{"name": "live", "target": "ds"}]}"#,
            )
            .unwrap();
        }
        let server = Server::bind(
            "127.0.0.1:0",
            [("other".to_owned(), open("other"))],
            Options {
                admin_token: Some(TOKEN.to_owned()),
                location: Some(location.clone()),
                ..Options::default()
            },
        )
        .unwrap();
        let handle = server.handle();
        let flags = ["ds", "live"].map(|name| (name.to_owned(), "ds".to_owned()));
        handle.set_opening(flags.into_iter().filter(|_| from_a_flag));
        let s = Serving {
            child: None,
            base: format!("http://{}", server.address()),
            lines: std::sync::mpsc::channel().1,
        };
        server.spawn();
        for (method, path) in [
            ("POST", "/$/datasets?name=ds"),
            ("POST", "/$/datasets?name=/ds"),
            ("POST", "/$/datasets?name=ds&type=disk"),
            ("POST", "/$/datasets?name=ds&alias-of=other"),
            ("POST", "/$/datasets?name=new&alias-of=ds"),
            ("POST", "/$/datasets?name=live"),
            ("POST", "/$/datasets/ds/swap?to=other"),
            ("POST", "/$/datasets/live/swap?to=other"),
            ("DELETE", "/$/datasets/ds?delete-files=true&force=true"),
            ("DELETE", "/$/datasets/live"),
        ] {
            match s.admin(method, path).call() {
                Err(ureq::Error::Status(503, r)) => {
                    assert_eq!(r.header("Retry-After"), Some("1"), "{method} {path}");
                    let said = r.into_string().unwrap();
                    assert!(said.contains("still being opened"), "{path}: {said}");
                }
                other => panic!("{method} {path}: {other:?}"),
            }
        }
        // Other names are free, and a change under one keeps the file's entries.
        s.post("/$/datasets", &[("name", "free"), ("type", "disk")]);
        assert_eq!(s.names(), ["free", "other"]);

        if from_a_flag {
            handle.attach("ds", open("ds"), Some(location.join("ds")));
            handle.alias("live", "ds");
        } else {
            assert_eq!(handle.restore_kept().unwrap(), ["ds"]);
            // One that was left out, its directory gone, is no longer on its way.
            s.post("/$/datasets", &[("name", "lost")]);
            s.admin("DELETE", "/$/datasets/lost").call().unwrap();
        }
        assert_eq!(s.names(), ["ds", "free", "live -> ds", "other"]);
        assert_eq!(s.count("live", "?s ?p ?o"), 3);
        // Once open, the names answer as those of any dataset.
        let taken = s.admin("POST", "/$/datasets?name=ds").call();
        assert!(matches!(taken, Err(ureq::Error::Status(409, _))));
        s.post("/$/datasets/live/swap", &[("to", "other")]);
        s.admin("DELETE", "/$/datasets/live").call().unwrap();
        s.admin("DELETE", "/$/datasets/ds").call().unwrap();
        assert_eq!(s.names(), ["free", "other"]);
    }
}

/// The status and the text of an answer, and that a 503 says when to try again.
fn answer(r: Result<ureq::Response, ureq::Error>) -> (u16, String) {
    let r = match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let (status, retry) = (r.status(), r.header("Retry-After").map(str::to_owned));
    let said = r.into_string().unwrap();
    assert_eq!(status == 503, retry.as_deref() == Some("1"), "{said}");
    (status, said)
}

/// #1580: a request for a dataset or alias that is still being opened answers 503 with
/// `Retry-After`, not the 404 of one that does not exist.
#[test]
fn a_request_for_a_dataset_that_is_still_being_opened_answers_503() {
    use tripletrail_server::{Mode, Options, Server, open_dataset};
    let dir = tripletrail_testdir::tempdir("kept-opening-503");
    let location = dir.join("data");
    let open = |name: &str| open_dataset(&location.join(name), Mode::ReadWrite).unwrap();
    open("ds")
        .update("INSERT DATA { <http://data.example/id/a> <http://ex/p> 1, 2, 3 }")
        .unwrap();
    std::fs::write(
        location.join(".datasets.json"),
        r#"{"version": 1, "datasets": [{"name": "ds"}],
            "aliases": [{"name": "live", "target": "ds"}]}"#,
    )
    .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        Vec::new(),
        Options {
            location: Some(location.clone()),
            base_iris: vec![("http://data.example/id/".to_owned(), "ds".to_owned())],
            ..Options::default()
        },
    )
    .unwrap();
    let handle = server.handle();
    let own = |name: &str| (name.to_owned(), name.to_owned());
    handle.set_opening([own("first")]);
    let base = format!("http://{}", server.address());
    server.spawn();
    let get = |path: &str| answer(ureq::get(&format!("{base}{path}")).call());
    let post = |path: &str, kind: &str, body: &str| {
        let r = ureq::post(&format!("{base}{path}")).set("Content-Type", kind);
        answer(r.send_string(body))
    };
    let insert = "INSERT DATA { <http://data.example/id/a> <http://ex/p> 4 }";
    let update = "application/sparql-update";
    let iri = || {
        let r = ureq::get(&format!("{base}/id/a")).set("X-Forwarded-Host", "data.example");
        answer(r.call())
    };

    for name in ["ds", "live"] {
        for path in [
            "?query=ASK%7B%7D",
            "/query?query=ASK%7B%7D",
            "/sparql?query=ASK%7B%7D",
            "/data?default",
            "/api/classes",
            "/ogc/collections",
            "/tiles/x/0/0/0",
        ] {
            let (status, said) = get(&format!("/{name}{path}"));
            assert_eq!(status, 503, "/{name}{path}: {said}");
            assert!(
                said.contains(&format!("{name} is still being opened")),
                "{said}"
            );
        }
        assert_eq!(post(&format!("/{name}/update"), update, insert).0, 503);
        assert_eq!(post(&format!("/{name}/data"), "text/turtle", "").0, 503);
        for path in [
            format!("/rdf4j-server/repositories/{name}?query=ASK%7B%7D"),
            format!("/repositories/{name}/size"),
            format!("/$/datasets/{name}"),
            format!("/$/stats/{name}"),
        ] {
            assert_eq!(get(&path).0, 503, "{path}");
        }
        // What will not be there once the dataset is open is not there now.
        assert_eq!(get(&format!("/{name}/nothing")).0, 404);
    }
    assert_eq!(iri().0, 503);
    // A name the server does not know, and the paths without a name, as there are two.
    for path in [
        "/none/query?query=ASK%7B%7D",
        "/query?query=ASK%7B%7D",
        "/rdf4j-server/repositories/none/size",
        "/$/datasets/none",
        "/$/stats/none",
    ] {
        assert_eq!(get(path).0, 404, "{path}");
    }

    // One is open, the other is not yet: a path without a name does not go to the first.
    handle.attach("first", open("first"), None);
    assert_eq!(post("/update", update, insert).0, 404);
    assert_eq!(get("/first/query?query=ASK%7B%7D").0, 200);
    assert_eq!(get("/ds/query?query=ASK%7B%7D").0, 503);

    assert_eq!(handle.restore_kept().unwrap(), ["ds"]);
    for name in ["ds", "live"] {
        assert_eq!(get(&format!("/{name}/query?query=ASK%7B%7D")).0, 200);
        assert_eq!(get(&format!("/$/datasets/{name}")).0, 200);
    }
    assert_eq!(iri().0, 200);

    // The only dataset, while it is being opened.
    let server = Server::bind("127.0.0.1:0", Vec::new(), Options::default()).unwrap();
    let handle = server.handle();
    handle.set_opening([own("only"), ("alias".to_owned(), "only".to_owned())]);
    let url = format!("http://{}/query?query=ASK%7B%7D", server.address());
    server.spawn();
    let (status, said) = answer(ureq::get(&url).call());
    assert_eq!(status, 503, "{said}");
    assert!(said.contains("only is still being opened"), "{said}");
    handle.attach("only", tripletrail::Engine::new_tripletrail(), None);
    handle.alias("alias", "only");
    assert_eq!(answer(ureq::get(&url).call()).0, 200);
}
