//! Where a load's time went (#730) is written for `tripletrail load`, whose job the load is,
//! and not for the small file `serve --load` loads on the way to serving it (#898).

use std::io::{BufRead, BufReader};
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
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut child = tripletrail()
        .current_dir(&dir)
        .args(["serve", "--load", "stations.ttl", "--bind"])
        .arg(format!("127.0.0.1:{port}"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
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
fn load_writes_its_steps_however_small_the_file() {
    let dir = tripletrail_testdir::tempdir("load-steps-load");
    std::fs::write(dir.join("stations.ttl"), STATIONS).unwrap();
    let out = tripletrail()
        .current_dir(&dir)
        .args([
            "load",
            "--location",
            "db",
            "--dataset",
            "ds",
            "stations.ttl",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("load step read: "), "{stderr}");
    assert!(stderr.contains("load step write: "), "{stderr}");
}
