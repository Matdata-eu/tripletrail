//! Upgrade in place (#431): every released TripleTrail's datasets open with this one as they
//! are. Each fixture in `tests/upgrade/fixtures/<version>/` was loaded and served once by that
//! release's own binary (`tests/upgrade/make-fixture.sh`): its store, spatial index and named
//! routing network are on disk as that release wrote them, with the answers it gave to
//! `tests/upgrade/queries/*.rq`. This build serves a copy of each, gives the same answers, takes
//! an insert and a delete, and gives them back after a restart.

#[path = "support/listening.rs"]
mod listening;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn upgrade_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrade")
}

/// The `FORMAT` of each release's datasets (`tests/upgrade/formats.tsv`, #518): the line
/// `make-fixture.sh` writes with the fixture, as the release's notes give it.
fn formats() -> Vec<(String, String)> {
    std::fs::read_to_string(upgrade_dir().join("formats.tsv"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (version, format) = l
                .split_once('\t')
                .unwrap_or_else(|| panic!("formats.tsv: {l:?} is not VERSION<tab>FORMAT"));
            (version.to_owned(), format.trim().to_owned())
        })
        .collect()
}

/// The fixtures, oldest release first.
fn fixtures() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(upgrade_dir().join("fixtures"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("data").is_dir())
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), p))
        .collect();
    out.sort();
    out
}

/// A copy of `from` in `to`: opening a dataset writes to it, and the fixture stays as made.
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// `tripletrail serve` of this build on the dataset `kg` at `location`, stopped when dropped.
struct Served {
    child: Child,
    base: String,
}

impl Served {
    /// `what` names the release whose dataset it opens, for the messages.
    fn start(location: &Path, what: &str) -> Self {
        Self::start_with(location, what, &[])
    }

    /// [`Served::start`] with more options of `serve`.
    fn start_with(location: &Path, what: &str, more: &[&str]) -> Self {
        let started = listening::spawn(
            Command::new(env!("CARGO_BIN_EXE_tripletrail"))
                // The releases wrote TripleTrail stores: not Oxigraph's, which CI runs the
                // tests on again with TRIPLETRAIL_STORE=oxigraph.
                .env_remove("TRIPLETRAIL_STORE")
                .args(["serve", "--dataset", "kg", "--no-warm-up"])
                .args(["--bind", "127.0.0.1:0"])
                .arg("--location")
                .arg(location)
                .args(more)
                .stdout(Stdio::null()),
        );
        let base = started.base();
        let lines = started.lines;
        let mut served = Self {
            child: started.child,
            base,
        };
        let start = Instant::now();
        loop {
            if let Ok(r) = ureq::get(&format!("{}/$/ready", served.base)).call()
                && r.status() == 200
            {
                return served;
            }
            if let Some(status) = served.child.try_wait().unwrap() {
                // Its standard error: the reading ends with the process.
                let err = lines.iter().collect::<Vec<_>>().join("\n");
                panic!("serve of {what}'s dataset stopped ({status}):\n{err}");
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "{what}: serve not ready"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn csv(&self, query: &str) -> String {
        ureq::post(&format!("{}/kg/query", self.base))
            .set("Accept", "text/csv")
            .send_form(&[("query", query)])
            .unwrap_or_else(|e| panic!("{query}: {e}"))
            .into_string()
            .unwrap()
            .replace('\r', "")
    }

    fn update(&self, update: &str) {
        ureq::post(&format!("{}/kg/update", self.base))
            .send_form(&[("update", update)])
            .unwrap_or_else(|e| panic!("{update}: {e}"));
    }

    /// Stops the server as an operator would (SIGINT), so it closes the store.
    fn stop(mut self) {
        let _ = Command::new("kill")
            .args(["-INT", &self.child.id().to_string()])
            .status();
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "serve did not stop"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Every query of `tests/upgrade/queries` answers on `served` as the release did.
fn same_answers(version: &str, fixture: &Path, served: &Served) {
    let mut queries: Vec<PathBuf> = std::fs::read_dir(upgrade_dir().join("queries"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    queries.sort();
    assert_eq!(queries.len(), 4, "{queries:?}");
    for q in queries {
        let name = q.file_stem().unwrap().to_string_lossy().into_owned();
        let expected =
            std::fs::read_to_string(fixture.join("expected").join(format!("{name}.csv"))).unwrap();
        assert!(
            expected.lines().count() > 1,
            "{version} {name}: no rows expected"
        );
        let got = served.csv(&std::fs::read_to_string(&q).unwrap());
        assert_eq!(
            got, expected,
            "{version}: {name} answers otherwise than {version} did"
        );
    }
}

/// `version` in an order that semver agrees with: the release numbers, then a release above
/// any pre-release of it (`0.4.0-dev` < `0.4.0`).
fn version_order(version: &str) -> (Vec<u64>, bool) {
    let (release, pre) = version
        .split_once('-')
        .map_or((version, None), |(r, p)| (r, Some(p)));
    let numbers = release
        .split('.')
        .map(|n| {
            n.parse()
                .unwrap_or_else(|_| panic!("{version:?} is not a version"))
        })
        .collect();
    (numbers, pre.is_none())
}

/// A build says it is at least as new as every release before it (#900): main moves to the
/// next minor's `-dev` once a minor is cut, so its `--version` is never an older release's.
#[test]
fn this_build_is_newer_than_every_release_before_it() {
    let this = env!("CARGO_PKG_VERSION");
    for (release, _) in formats() {
        assert!(
            version_order(this) >= version_order(&release),
            "this build says {this}, older than the release {release}: set the workspace version \
             (CONTRIBUTING.md, \"Releasing\")"
        );
    }
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .arg("--version")
        .output()
        .unwrap();
    let shown = String::from_utf8(out.stdout).unwrap();
    assert!(shown.starts_with(&format!("tripletrail {this}")), "{shown}");
}

const COUNT_NEW: &str = "SELECT (COUNT(*) AS ?n) WHERE { <http://example.org/up/new> ?p ?o }";
const COUNT_S0: &str = "SELECT (COUNT(*) AS ?n) WHERE { <http://example.org/up/s0_0> ?p ?o }";

#[test]
fn every_release_opens_answers_and_takes_writes_in_place() {
    let fixtures = fixtures();
    let formats = formats();
    assert!(
        fixtures.iter().any(|(v, _)| v == "0.1.0") && fixtures.iter().any(|(v, _)| v == "0.2.0"),
        "{fixtures:?}"
    );
    for (version, fixture) in fixtures {
        // The format each release's notes give.
        let format = &formats
            .iter()
            .find(|(v, _)| *v == version)
            .unwrap_or_else(|| panic!("add {version}'s store format to tests/upgrade/formats.tsv"))
            .1;
        let written = std::fs::read_to_string(fixture.join("data/kg/FORMAT")).unwrap();
        assert_eq!(written.trim(), format, "{version}'s FORMAT");

        let dir = tripletrail_testdir::tempdir("upgrade");
        copy(&fixture.join("data"), &dir);
        let before = store_info(&dir);
        // Opened as it is (`--upgrade manual`): this test is of the files the release wrote,
        // and `serve`'s own upgrade (#517) has tests of its own below.
        let served = Served::start_with(&dir, &version, &["--upgrade", "manual"]);
        same_answers(&version, &fixture, &served);
        // A write on the old files: an insert, and a delete of a station's label.
        assert_eq!(served.csv(COUNT_S0), "n\n4\n");
        served.update(
            "INSERT DATA { <http://example.org/up/new> <http://www.w3.org/2000/01/rdf-schema#label> \"Added after the upgrade\" } ;
             DELETE DATA { <http://example.org/up/s0_0> <http://www.w3.org/2000/01/rdf-schema#label> \"Junction 0 0\"@en }",
        );
        assert_eq!(served.csv(COUNT_NEW), "n\n1\n");
        assert_eq!(served.csv(COUNT_S0), "n\n3\n");
        served.stop();

        // After a restart, the writes are there, and the rest answers as before: the search
        // finds one junction fewer, the route and the box are the same.
        let served = Served::start_with(&dir, &version, &["--upgrade", "manual"]);
        assert_eq!(served.csv(COUNT_NEW), "n\n1\n", "{version} after reopen");
        assert_eq!(served.csv(COUNT_S0), "n\n3\n", "{version} after reopen");
        let search = served.csv(
            "PREFIX tt: <http://w3id.org/tripletrail/fn#> SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE { ?s tt:search \"junction\" }",
        );
        assert_eq!(search, "n\n57\n", "{version} after reopen");
        for name in ["route", "spatial"] {
            let q =
                std::fs::read_to_string(upgrade_dir().join(format!("queries/{name}.rq"))).unwrap();
            let expected =
                std::fs::read_to_string(fixture.join(format!("expected/{name}.csv"))).unwrap();
            assert_eq!(served.csv(&q), expected, "{version}: {name} after reopen");
        }
        served.stop();
        // This build may have rewritten files, but a dataset stays of a format it reads.
        let after = std::fs::read_to_string(dir.join("kg/FORMAT")).unwrap();
        assert!(after.trim().parse::<u32>().is_ok(), "{after}");
        // The checkpoints after the writes carry the release's dictionary over (#519): the
        // first piece is linked as it was, and a new piece holds the new terms. In a dataset
        // that keeps WKT in binary form that piece is in the format of the CRS tags (#456:
        // `OXGSDIC8`, or 9 with namespaces), geometries or not; otherwise it stays in the
        // dictionary's own version (0.1.0's OXGSDIC3 stays OXGSDIC3). The files still older
        // than this build writes are the release's own geometries and dictionaries with
        // geometry keys, which `store upgrade` rewrites (the next test), never a file these
        // checkpoints wrote.
        let info = store_info(&dir);
        let files = |info: &serde_json::Value| info["files"].as_array().unwrap().clone();
        let tag = |info: &serde_json::Value, name: &str| {
            files(info)
                .iter()
                .find(|f| f["name"] == name)
                .map(|f| f["tag"].as_str().unwrap().to_owned())
        };
        let dict = tag(&before, "dict.bin").unwrap();
        assert_eq!(
            tag(&info, "dict.bin").as_ref(),
            Some(&dict),
            "{version}: {info}"
        );
        let pieces = |info: &serde_json::Value| -> Vec<String> {
            files(info)
                .iter()
                .filter_map(|f| f["name"].as_str())
                .filter(|n| n.starts_with("dict-") && n.ends_with(".bin"))
                .map(str::to_owned)
                .collect()
        };
        let (had, has) = (pieces(&before), pieces(&info));
        assert!(
            has.len() > had.len(),
            "{version}: a new dictionary piece: {info}"
        );
        for piece in has.iter().filter(|p| !had.contains(p)) {
            let t = tag(&info, piece).unwrap();
            assert!(
                t == dict || t == "OXGSDIC8" || t == "OXGSDIC9",
                "{version}: {piece} is {t}: {info}"
            );
        }
        let older = |info: &serde_json::Value| -> Vec<(String, String)> {
            files(info)
                .iter()
                .filter(|f| f["version"] == "older")
                .map(|f| {
                    (
                        f["name"].as_str().unwrap().to_owned(),
                        f["tag"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        };
        let was_older = older(&before);
        let still_older = older(&info);
        assert!(
            still_older.iter().all(|f| was_older.contains(f)),
            "{version}: a checkpoint wrote an older file: {info}"
        );
        assert_eq!(
            info["upToDate"],
            still_older.is_empty(),
            "{version}: {info}"
        );
    }
}

#[test]
fn a_newer_format_is_refused_as_newer_not_as_corrupt() {
    let (_, fixture) = fixtures().pop().unwrap();
    let dir = tripletrail_testdir::tempdir("upgrade-newer");
    copy(&fixture.join("data"), &dir);
    std::fs::write(dir.join("kg/FORMAT"), "99\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .env_remove("TRIPLETRAIL_STORE")
        .args([
            "query",
            "--dataset",
            "kg",
            "--query",
            "ASK {}",
            "--location",
        ])
        .arg(&*dir)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(
        err.contains("format 99") && err.contains("written by a newer TripleTrail"),
        "{err}"
    );
    assert!(!err.to_lowercase().contains("corrupt"), "{err}");
    // Nothing was changed.
    assert_eq!(
        std::fs::read_to_string(dir.join("kg/FORMAT")).unwrap(),
        "99\n"
    );
}

/// `tripletrail store …` on the dataset `kg` at `location`: its exit status and output.
fn store_command(args: &[&str], location: &Path) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .env_remove("TRIPLETRAIL_STORE")
        .arg("store")
        .args(args)
        .args(["--dataset", "kg", "--location"])
        .arg(location)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// `store info --json` of the dataset `kg` at `location`.
fn store_info(location: &Path) -> serde_json::Value {
    let (ok, out, err) = store_command(&["info", "--json"], location);
    assert!(ok, "{err}");
    serde_json::from_str(&out).unwrap()
}

/// `store info` and `store upgrade` (#516) on each release's dataset: every file's version,
/// then a rewrite of the checkpoint (forced by a file marked as an older version) that leaves
/// no older file and the same answers, in a dataset that opens to write and to read.
#[test]
fn every_release_is_upgraded_in_place_with_the_same_answers() {
    let mut older_files = 0;
    for (version, fixture) in fixtures() {
        let dir = tripletrail_testdir::tempdir("store-upgrade");
        copy(&fixture.join("data"), &dir);
        let info = store_info(&dir);
        let files = info["files"].as_array().unwrap();
        assert!(
            files
                .iter()
                .any(|f| f["name"] == "dict.bin"
                    && f["tag"].as_str().unwrap().starts_with("OXGSDIC")),
            "{version}: {info}"
        );
        // The releases' older files are their geometries (before the CRS tags of #456) and
        // dictionaries with geometry keys: versions this build reads and no longer writes.
        for f in files.iter().filter(|f| f["version"] == "older") {
            older_files += 1;
            let name = f["name"].as_str().unwrap();
            let tag = f["tag"].as_str().unwrap();
            assert!(
                (name.starts_with("geoms") && tag == "OXGSGEO3")
                    || (name.starts_with("dict") && ["OXGSDIC5", "OXGSDIC7"].contains(&tag)),
                "{version}: {info}"
            );
        }
        assert!(
            files.iter().all(|f| f["version"] != "newer"),
            "{version}: {info}"
        );
        assert_eq!(
            info["upToDate"],
            files.iter().all(|f| f["version"] != "older"),
            "{version}: {info}"
        );

        // stats.bin of version 1, which this build reads (and counts again).
        let generation = info["checkpoint"].as_u64().unwrap();
        let stats = dir.join(format!("kg/checkpoint-{generation}/stats.bin"));
        let mut bytes = std::fs::read(&stats).unwrap();
        bytes[..8].copy_from_slice(b"OXGSSTA1");
        std::fs::write(&stats, bytes).unwrap();
        let info = store_info(&dir);
        assert_eq!(info["upToDate"], false, "{version}: {info}");
        let (ok, out, _) = store_command(&["upgrade", "--dry-run"], &dir);
        assert!(ok && out.contains("stats.bin is OXGSSTA1"), "{out}");
        assert_eq!(store_info(&dir)["checkpoint"], generation);

        let (ok, out, err) = store_command(&["upgrade"], &dir);
        assert!(ok, "{version}: {err}");
        assert!(out.contains("up to date"), "{version}: {out}");
        assert!(
            err.contains("upgrade: rewrite checkpoint"),
            "{version}: {err}"
        );
        let info = store_info(&dir);
        assert_eq!(info["upToDate"], true, "{version}: {info}");
        assert_eq!(info["checkpoint"], generation + 1, "{version}: {info}");
        assert!(
            info["files"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["version"] != "older"),
            "{version}: {info}"
        );
        // One checkpoint left: the store and the new one.
        let checkpoints = std::fs::read_dir(dir.join("kg"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("checkpoint-"))
            .count();
        assert_eq!(checkpoints, 1, "{version}");

        // Read-only, then to write: the same answers, and a write.
        let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .env_remove("TRIPLETRAIL_STORE")
            .args([
                "query",
                "--dataset",
                "kg",
                "--query",
                COUNT_S0,
                "--location",
            ])
            .arg(&*dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let served = Served::start(&dir, &version);
        same_answers(&version, &fixture, &served);
        served.update(
            "INSERT DATA { <http://example.org/up/new> <http://www.w3.org/2000/01/rdf-schema#label> \"Added after the upgrade\" }",
        );
        assert_eq!(served.csv(COUNT_NEW), "n\n1\n");
        served.stop();
    }
    // The releases' geometries are older than the CRS tags: rewritten here for real.
    assert!(older_files > 0);
}

#[test]
fn store_upgrade_refuses_a_dataset_a_server_has_open() {
    let (version, fixture) = fixtures().pop().unwrap();
    let dir = tripletrail_testdir::tempdir("store-upgrade-open");
    copy(&fixture.join("data"), &dir);
    let served = Served::start(&dir, &version);
    let (ok, _, err) = store_command(&["upgrade"], &dir);
    assert!(!ok && err.contains("open in a server"), "{err}");
    served.stop();
}

/// `POST /$/datasets/{name}/upgrade` (#516): the rewrite on a dataset the server has open, in
/// a task, while it keeps answering; `GET` gives what `store info --json` gives.
#[test]
fn the_admin_task_upgrades_a_dataset_while_it_is_served() {
    let (version, fixture) = fixtures().pop().unwrap();
    let dir = tripletrail_testdir::tempdir("store-upgrade-task");
    copy(&fixture.join("data"), &dir);
    let generation = store_info(&dir)["checkpoint"].as_u64().unwrap();
    let stats = dir.join(format!("kg/checkpoint-{generation}/stats.bin"));
    let mut bytes = std::fs::read(&stats).unwrap();
    bytes[..8].copy_from_slice(b"OXGSSTA1");
    std::fs::write(&stats, bytes).unwrap();

    // As it is: not upgraded as it opens (#517).
    let served = Served::start_with(&dir, &version, &["--upgrade", "manual"]);
    // The spatial index built as the dataset opens is saved with its checkpoint on a thread
    // of its own (#491), which adds `spatial.key` there: wait for it, so that the two listings
    // below see the same files.
    let key = dir.join(format!("kg/checkpoint-{generation}/spatial.key"));
    for _ in 0..100 {
        if key.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let url = format!("{}/$/datasets/kg/upgrade", served.base);
    let json = |r: ureq::Response| -> serde_json::Value {
        serde_json::from_str(&r.into_string().unwrap()).unwrap()
    };
    let info = json(ureq::get(&url).call().unwrap());
    assert_eq!(info["upToDate"], false, "{info}");
    assert_eq!(info["steps"][0]["kind"], "rewrite", "{info}");
    let plan = json(ureq::post(&format!("{url}?dry=true")).call().unwrap());
    assert_eq!(plan, info);

    let started = ureq::post(&url).call().unwrap();
    assert_eq!(started.status(), 202);
    let id = json(started)["taskId"].as_str().unwrap().to_owned();
    let task_url = format!("{}/$/tasks/{id}", served.base);
    let begun = Instant::now();
    let task = loop {
        let task = json(ureq::get(&task_url).call().unwrap());
        if task.get("finished").is_some() {
            break task;
        }
        assert!(begun.elapsed() < Duration::from_secs(60), "{task}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(task["task"], "Upgrade", "{task}");
    assert_eq!(task["success"], true, "{task}");
    assert!(
        task["message"]
            .as_str()
            .unwrap()
            .contains("stats.bin is OXGSSTA1"),
        "{task}"
    );
    assert_eq!(task["store"]["upToDate"], true, "{task}");
    assert_eq!(task["store"]["checkpoint"], generation + 1, "{task}");
    let info = json(ureq::get(&url).call().unwrap());
    assert_eq!(info["upToDate"], true, "{info}");

    // Still answering, and to write.
    same_answers(&version, &fixture, &served);
    served.update(
        "INSERT DATA { <http://example.org/up/new> <http://www.w3.org/2000/01/rdf-schema#label> \"Added after the upgrade\" }",
    );
    assert_eq!(served.csv(COUNT_NEW), "n\n1\n");
    // Up to date: the task has nothing to do.
    let id = json(ureq::post(&url).call().unwrap())["taskId"]
        .as_str()
        .unwrap()
        .to_owned();
    let task_url = format!("{}/$/tasks/{id}", served.base);
    let task = loop {
        let task = json(ureq::get(&task_url).call().unwrap());
        if task.get("finished").is_some() {
            break task;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(task["message"], "up to date: nothing to do", "{task}");
    served.stop();
    // The store is up to date on disk too.
    assert_eq!(store_info(&dir)["upToDate"], true);
}

/// Marks `stats.bin` of the current checkpoint of `kg` at `location` as of version 1, which
/// this build reads and an upgrade rewrites: an upgrade to run even where every file of the
/// release is current. Returns the checkpoint's generation.
fn age_stats(location: &Path) -> u64 {
    let generation = store_info(location)["checkpoint"].as_u64().unwrap();
    let stats = location.join(format!("kg/checkpoint-{generation}/stats.bin"));
    let mut bytes = std::fs::read(&stats).unwrap();
    bytes[..8].copy_from_slice(b"OXGSSTA1");
    std::fs::write(&stats, bytes).unwrap();
    generation
}

/// Every file under `dir` with its bytes, by path relative to it.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                let rel = e.path().strip_prefix(dir).unwrap().to_owned();
                out.push((rel, std::fs::read(e.path()).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// The files of a checkpoint directory that a restore point keeps: all but `spatial.key`, the
/// saved spatial index's key (#491). A restore point leaves it out by design (#748), so a
/// rollback gives the checkpoint without it and the index is built again; a release whose
/// checkpoint already holds one (0.4.0 on) would otherwise never compare equal.
fn checkpoint_files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = files(dir);
    out.retain(|(rel, _)| rel != Path::new("spatial.key"));
    out
}

/// `serve --upgrade auto` (#517), the default, on each release's dataset: upgraded as it
/// opens, with a restore point beside it and the release's answers; `store rollback` then
/// brings back the checkpoint of before, byte for byte.
#[test]
fn every_release_is_upgraded_as_it_opens_and_rolled_back() {
    for (version, fixture) in fixtures() {
        let dir = tripletrail_testdir::tempdir("auto-upgrade");
        copy(&fixture.join("data"), &dir);
        let generation = age_stats(&dir);
        let before = checkpoint_files(&dir.join(format!("kg/checkpoint-{generation}")));

        let served = Served::start(&dir, &version);
        same_answers(&version, &fixture, &served);
        served.stop();
        let info = store_info(&dir);
        assert_eq!(info["upToDate"], true, "{version}: {info}");
        assert_eq!(info["checkpoint"], generation + 1, "{version}: {info}");
        let point = &info["restorePoint"];
        let name = format!("pre-upgrade-{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(point["name"], name.as_str(), "{version}: {info}");
        assert_eq!(point["checkpoint"], generation, "{version}: {info}");
        assert_eq!(
            point["upgradedCheckpoint"],
            generation + 1,
            "{version}: {info}"
        );
        assert!(dir.join("kg").join(&name).is_dir());
        let (ok, out, _) = store_command(&["info"], &dir);
        assert!(
            ok && out.contains(&format!("restore point {name}")),
            "{out}"
        );

        let (ok, out, err) = store_command(&["rollback"], &dir);
        assert!(ok, "{version}: {err}");
        assert!(
            out.contains(&format!("rolled back to checkpoint-{generation}"))
                && out.contains("nothing was written since the upgrade"),
            "{version}: {out}"
        );
        let info = store_info(&dir);
        assert_eq!(info["checkpoint"], generation, "{version}: {info}");
        assert!(info["restorePoint"].is_null(), "{version}: {info}");
        assert_eq!(
            checkpoint_files(&dir.join(format!("kg/checkpoint-{generation}"))),
            before,
            "{version}: the checkpoint of before the upgrade"
        );
        // Served as it is now (the release's own binary does so in the Upgrade forward
        // workflow, .github/scripts/upgrade-rollback.sh).
        let served = Served::start_with(&dir, &version, &["--upgrade", "manual"]);
        same_answers(&version, &fixture, &served);
        served.stop();
    }
}

/// Writes after the upgrade: `store rollback` says what it would drop and changes nothing
/// without --force; `store upgrade --finish` removes the restore point.
#[test]
fn a_rollback_that_drops_writes_needs_force() {
    let (version, fixture) = fixtures().pop().unwrap();
    let dir = tripletrail_testdir::tempdir("rollback-force");
    copy(&fixture.join("data"), &dir);
    let generation = age_stats(&dir);
    let served = Served::start(&dir, &version);
    served.update(
        "INSERT DATA { <http://example.org/up/new> <http://www.w3.org/2000/01/rdf-schema#label> \"Added after the upgrade\" }",
    );
    served.stop();
    let unchanged = files(&dir);
    let (ok, _, err) = store_command(&["rollback"], &dir);
    assert!(!ok, "{err}");
    // The insert, and the checkpoint the server wrote of it as it stopped.
    assert!(
        err.contains("1 transaction logged and 1 checkpoint with all it folded in")
            && err.contains("--force"),
        "{err}"
    );
    assert_eq!(files(&dir), unchanged);
    let (ok, out, err) = store_command(&["rollback", "--force"], &dir);
    assert!(ok, "{err}");
    assert!(out.contains("dropped 1 transaction logged"), "{out}");
    assert_eq!(store_info(&dir)["checkpoint"], generation);
    let served = Served::start_with(&dir, &version, &["--upgrade", "manual"]);
    assert_eq!(served.csv(COUNT_NEW), "n\n0\n");
    same_answers(&version, &fixture, &served);
    served.stop();

    // Upgraded again, then finished: no restore point, and no rollback.
    let served = Served::start(&dir, &version);
    served.stop();
    assert!(!store_info(&dir)["restorePoint"].is_null());
    let (ok, out, err) = store_command(&["upgrade", "--finish"], &dir);
    assert!(ok && out.contains("restore point removed"), "{out}{err}");
    assert!(store_info(&dir)["restorePoint"].is_null());
    let (ok, _, err) = store_command(&["rollback", "--force"], &dir);
    assert!(!ok && err.contains("no restore point"), "{err}");
}

/// `serve --upgrade refuse`: the server stops, naming `store upgrade`, and the dataset is
/// byte for byte as it was.
#[test]
fn refuse_leaves_the_dataset_unchanged() {
    let (version, fixture) = fixtures().pop().unwrap();
    let dir = tripletrail_testdir::tempdir("upgrade-refuse");
    copy(&fixture.join("data"), &dir);
    age_stats(&dir);
    let before = files(&dir);
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .env_remove("TRIPLETRAIL_STORE")
        .args([
            "serve",
            "--dataset",
            "kg",
            "--no-warm-up",
            "--upgrade",
            "refuse",
            "--bind",
            "127.0.0.1:0",
        ])
        .arg("--location")
        .arg(&*dir)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{version}: {err}");
    assert!(err.contains("tripletrail store upgrade"), "{err}");
    assert_eq!(
        files(&dir),
        before,
        "{version}: --upgrade refuse changed the dataset"
    );
}

/// A kill during the automatic upgrade, wherever it lands: the dataset opens at the next
/// start, which finishes the upgrade, and the restore point is the dataset of before.
#[test]
fn a_kill_during_the_automatic_upgrade_is_finished_by_the_next_start() {
    use std::io::BufRead;
    let (version, fixture) = fixtures().pop().unwrap();
    let dir = tripletrail_testdir::tempdir("upgrade-kill");
    copy(&fixture.join("data"), &dir);
    let generation = age_stats(&dir);
    let before = checkpoint_files(&dir.join(format!("kg/checkpoint-{generation}")));
    let mut child = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .env_remove("TRIPLETRAIL_STORE")
        .args([
            "serve",
            "--dataset",
            "kg",
            "--no-warm-up",
            "--bind",
            "127.0.0.1:0",
        ])
        .arg("--location")
        .arg(&*dir)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Killed as soon as it says it upgrades.
    let mut err = std::io::BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while err.read_line(&mut line).unwrap() > 0 && !line.contains("upgrade:") {
        line.clear();
    }
    assert!(line.contains("upgrade:"), "{line}");
    child.kill().unwrap();
    child.wait().unwrap();

    let served = Served::start(&dir, &version);
    same_answers(&version, &fixture, &served);
    served.stop();
    let info = store_info(&dir);
    assert_eq!(info["upToDate"], true, "{info}");
    assert_eq!(info["restorePoint"]["checkpoint"], generation, "{info}");
    assert!(
        !info["restorePoint"]["upgradedCheckpoint"].is_null(),
        "{info}"
    );
    let (ok, _, err) = store_command(&["rollback"], &dir);
    assert!(ok, "{err}");
    assert_eq!(
        checkpoint_files(&dir.join(format!("kg/checkpoint-{generation}"))),
        before
    );
    // The rolled-back dataset answers as the release did, its spatial index built again.
    let served = Served::start_with(&dir, &version, &["--upgrade", "manual"]);
    same_answers(&version, &fixture, &served);
    served.stop();
}

/// A full ordered dump of the dataset `kg` on `served`: every quad, graph by graph.
const DUMP: &str = "SELECT ?g ?s ?p ?o WHERE { { ?s ?p ?o } UNION { GRAPH ?g { ?s ?p ?o } } } ORDER BY ?g ?s ?p ?o";

/// The answers to compare before and after a compaction: the four fixture queries and the
/// full dump.
fn answers(served: &Served) -> Vec<String> {
    let mut queries: Vec<PathBuf> = std::fs::read_dir(upgrade_dir().join("queries"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    queries.sort();
    let mut out: Vec<String> = queries
        .iter()
        .map(|q| served.csv(&std::fs::read_to_string(q).unwrap()))
        .collect();
    out.push(served.csv(DUMP));
    out
}

/// `tripletrail store compact` (#759) on each release's dataset, served first (so its
/// routing network and spatial index are saved, and its files upgraded with a restore point)
/// and then left with about 400 early terms dead (`up/s0_0` and every label): the same
/// answers to the fixture queries and the same full dump, caches built again for the new
/// checkpoint, and a dataset that takes writes.
#[test]
fn every_release_is_compacted_with_the_same_answers() {
    for (version, fixture) in fixtures() {
        let dir = tripletrail_testdir::tempdir("store-compact");
        copy(&fixture.join("data"), &dir);
        let served = Served::start(&dir, &version);
        served.update(
            "DELETE WHERE { <http://example.org/up/s0_0> ?p ?o } ; \
             DELETE WHERE { GRAPH ?g { <http://example.org/up/s0_0> ?p ?o } } ; \
             DELETE WHERE { ?s <http://www.w3.org/2000/01/rdf-schema#label> ?l } ; \
             DELETE WHERE { GRAPH ?g { ?s <http://www.w3.org/2000/01/rdf-schema#label> ?l } }",
        );
        assert_eq!(served.csv(COUNT_S0), "n\n0\n", "{version}");
        let before = answers(&served);
        served.stop();
        let (ok, out, err) = store_command(&["compact"], &dir);
        assert!(ok, "{version}: {err}");
        let dropped: u64 = out
            .split("compacted in ")
            .nth(1)
            .and_then(|rest| rest.split(": ").nth(1))
            .and_then(|rest| rest.split(' ').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("{version}: {out}"));
        assert!(dropped > 100, "{version}: {out}");
        let info = store_info(&dir);
        assert_eq!(info["upToDate"], true, "{version}: {info}");
        let served = Served::start(&dir, &version);
        let after = answers(&served);
        for (b, a) in before.iter().zip(&after) {
            assert_eq!(a, b, "{version}: answers otherwise after the compaction");
        }
        served.update(
            "INSERT DATA { <http://example.org/up/new> <http://www.w3.org/2000/01/rdf-schema#label> \"Added after the compaction\" }",
        );
        assert_eq!(served.csv(COUNT_NEW), "n\n1\n");
        served.stop();
    }
}

/// `store compact` refuses a dataset whose files are of an older version, rather than
/// upgrading it with no restore point: `store upgrade` first, which keeps one.
#[test]
fn store_compact_refuses_a_dataset_not_up_to_date() {
    let mut refused = 0;
    for (version, fixture) in fixtures() {
        let dir = tripletrail_testdir::tempdir("compact-refuse");
        copy(&fixture.join("data"), &dir);
        if store_info(&dir)["upToDate"] == true {
            continue;
        }
        let before = files(&dir.join("kg"));
        let (ok, _, err) = store_command(&["compact"], &dir);
        assert!(!ok, "{version}: compacted a dataset not up to date");
        assert!(
            err.contains("is not up to date") && err.contains("store upgrade first"),
            "{version}: {err}"
        );
        assert_eq!(files(&dir.join("kg")), before, "{version}: changed");
        refused += 1;
        // After `store upgrade`, with its restore point kept, it is compacted.
        let (ok, _, err) = store_command(&["upgrade"], &dir);
        assert!(ok, "{version}: {err}");
        let (ok, out, err) = store_command(&["compact"], &dir);
        assert!(ok, "{version}: {err}");
        assert!(out.contains("dataset kg "), "{version}: {out}");
        assert!(
            !store_info(&dir)["restorePoint"].is_null(),
            "{version}: the restore point of the upgrade"
        );
    }
    assert!(refused > 0, "no release fixture is of an older version");
}
