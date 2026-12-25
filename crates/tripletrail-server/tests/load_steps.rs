//! Where a load's time went (#730) is written for `tripletrail load --verbose` and for slow
//! loads, not for a small file, by `serve --load` (#898) or `tripletrail load` (#1819).

#[path = "support/listening.rs"]
mod listening;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The README's quick start file: three stations.
const STATIONS: &str = r#"@prefix ex:   <http://example.org/> .
@prefix geo:  <http://www.opengis.net/ont/geosparql#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:brussels a ex:Station ; rdfs:label "Brussels Central" ;
  geo:hasGeometry [ geo:asWKT "POINT(4.3571 50.8456)"^^geo:wktLiteral ] .
ex:leuven a ex:Station ; rdfs:label "Leuven" ;
  geo:hasGeometry [ geo:asWKT "POINT(4.7158 50.8813)"^^geo:wktLiteral ] .
ex:antwerp a ex:Station ; rdfs:label "Antwerp Central" ;
  geo:hasGeometry [ geo:asWKT "POINT(4.4211 51.2172)"^^geo:wktLiteral ] .
"#;

fn tripletrail() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("TRIPLETRAIL_") {
            command.env_remove(name);
        }
    }
    command
}

#[test]
fn serve_load_of_a_small_file_writes_no_load_steps() {
    let dir = tripletrail_testdir::tempdir("load-steps-serve");
    std::fs::write(dir.join("stations.ttl"), STATIONS).unwrap();
    let started = listening::spawn(
        tripletrail()
            .current_dir(&dir)
            .args(["serve", "--load", "stations.ttl", "--bind", "127.0.0.1:0"])
            .stdout(Stdio::null()),
    );
    let (mut child, lines) = (started.child, started.lines);
    let mut seen = String::new();
    let deadline = Instant::now() + Duration::from_secs(120);
    while !seen.contains("map ready") {
        assert!(Instant::now() < deadline, "no map ready: {seen}");
        match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => {
                seen.push_str(&line);
                seen.push('\n');
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(e) => panic!("serve ended ({e}): {seen}"),
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(seen.contains("loaded stations.ttl in "), "{seen}");
    assert!(!seen.contains("load step"), "{seen}");
    assert!(
        seen.contains("ds: map ready: 1 collection and its facets in "),
        "{seen}"
    );
}

#[test]
fn load_writes_its_steps_only_when_asked() {
    let dir = tripletrail_testdir::tempdir("load-steps-load");
    std::fs::write(dir.join("stations.ttl"), STATIONS).unwrap();
    let load = |more: &[&str]| {
        let out = tripletrail()
            .current_dir(&dir)
            .args(["load", "--location", "db", "stations.ttl"])
            .args(more)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{stderr}");
        stderr
    };
    let stderr = load(&["--dataset", "short"]);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 2, "{stderr}");
    assert!(lines[0].starts_with("loaded stations.ttl in "), "{stderr}");
    assert_eq!(lines[1], "short has 12 quads");
    let stderr = load(&["--dataset", "long", "--verbose"]);
    assert!(stderr.contains("load step read: "), "{stderr}");
    assert!(stderr.contains("load step write: "), "{stderr}");
}
