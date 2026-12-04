//! `--slow-query-ms` logs the slow requests of the map, the OGC API, REST and GraphQL too,
//! with where their time went (#885), as it logs slow SPARQL queries.

use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Receiver;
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

/// A server of the stations that logs every request as slow, and the JSON lines of its
/// standard error.
fn serve(name: &str, extra: &[&str]) -> (Child, String, Receiver<Value>) {
    let dir = tripletrail_testdir::tempdir(name);
    std::fs::write(dir.join("stations.ttl"), STATIONS).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut command = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("TRIPLETRAIL_") {
            command.env_remove(name);
        }
    }
    let mut child = command
        .current_dir(&dir)
        .args(["serve", "--load", "stations.ttl", "--slow-query-ms", "0"])
        .args(extra)
        .arg("--bind")
        .arg(format!("127.0.0.1:{port}"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && send.send(v).is_err()
            {
                break;
            }
        }
    });
    let base = format!("http://127.0.0.1:{port}");
    let deadline = Instant::now() + Duration::from_secs(60);
    while ureq::get(&format!("{base}/$/ready")).call().is_err() {
        assert!(Instant::now() < deadline, "not ready");
        std::thread::sleep(Duration::from_millis(50));
    }
    (child, base, lines)
}

/// The next line of `lines` that `what` takes.
fn find(lines: &Receiver<Value>, what: impl Fn(&Value) -> bool) -> Option<Value> {
    loop {
        match lines.recv_timeout(Duration::from_secs(30)) {
            Ok(v) if what(&v) => return Some(v),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

fn slow_request(lines: &Receiver<Value>, path: &str) -> Value {
    find(lines, |l| l["event"] == "slow_request" && l["path"] == path)
        .unwrap_or_else(|| panic!("no slow_request line for {path}"))
}

#[test]
fn slow_map_ogc_rest_and_graphql_requests_are_logged_with_their_steps() {
    let (mut child, base, lines) = serve("slow-requests", &[]);
    let get = |path: &str| {
        let answer = ureq::get(&format!("{base}{path}")).call();
        assert!(answer.is_ok(), "{path}: {answer:?}");
    };
    get("/ds/ogc/collections/Station/items?limit=2&f=json");
    let items = slow_request(&lines, "/ds/ogc/collections/Station/items");
    get("/ds/tiles/facets/Station?bbox=4.3,50.8,4.4,50.9");
    let facets = slow_request(&lines, "/ds/tiles/facets/Station");
    get("/ds/api/v1/Station?limit=1");
    let rest = slow_request(&lines, "/ds/api/v1/Station");
    get("/ds/graphql?query=%7B__typename%7D");
    let graphql = slow_request(&lines, "/ds/graphql");
    // A SPARQL query is still logged as one, with its text, and not twice.
    get("/ds/sparql?query=ASK%7B%7D");
    let sparql = find(&lines, |l| l["event"] == "slow_query").expect("a slow_query line");
    let _ = child.kill();
    let _ = child.wait();

    assert_eq!(items["dataset"], "ds");
    assert_eq!(items["method"], "GET");
    assert_eq!(items["status"], 200);
    assert_eq!(
        items["params"],
        serde_json::json!({"limit": "2", "f": "json"})
    );
    assert!(items["ms"].is_number(), "{items}");
    // The items' query, by its hash: its text only when asked.
    let query = items["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == "query")
        .unwrap_or_else(|| panic!("no query step: {items}"));
    assert!(query["ms"].is_number(), "{items}");
    assert_eq!(query["query_hash"].as_str().unwrap().len(), 16, "{items}");
    assert!(query.get("text").is_none(), "{items}");
    assert_eq!(facets["params"]["bbox"], "4.3,50.8,4.4,50.9");
    assert!(facets["steps"].is_array(), "{facets}");
    assert!(rest["steps"].is_array(), "{rest}");
    assert_eq!(graphql["params"]["query"], "{__typename}");
    assert_eq!(sparql["text"], "ASK{}");
}

#[test]
fn the_queries_texts_are_logged_when_asked() {
    let (mut child, base, lines) = serve("slow-requests-texts", &["--slow-query-texts"]);
    ureq::get(&format!(
        "{base}/ds/ogc/collections/Station/items?limit=2&f=json"
    ))
    .call()
    .unwrap();
    let items = slow_request(&lines, "/ds/ogc/collections/Station/items");
    let _ = child.kill();
    let _ = child.wait();
    let steps = items["steps"].as_array().unwrap();
    assert!(
        steps
            .iter()
            .any(|s| s["step"] == "query" && s["text"].as_str().is_some_and(|t| !t.is_empty())),
        "{items}"
    );
}
