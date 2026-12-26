//! A validation keeps to the request's time limit, ends when its client goes away, and nested
//! shapes that share others take no exponential work (enterprise #274).
#![cfg(target_os = "linux")]

use std::io::Write;
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const PREFIXES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> . \
                        @prefix ex: <http://example.com/> .\n";
const NODES: usize = 150;

/// Every node has every node as `ex:p`: a recursive shape that counts them takes minutes, also
/// when each node is judged once at each depth.
fn slow() -> String {
    format!(
        "{PREFIXES} ex:S a sh:NodeShape ; sh:targetSubjectsOf ex:p ; \
         sh:property [ sh:path ex:p ; sh:qualifiedValueShape ex:S ; sh:qualifiedMaxCount 0 ] ."
    )
}

fn server(timeout: Option<Duration>, nodes: usize) -> String {
    server_in(timeout, nodes, None)
}

fn server_in(
    timeout: Option<Duration>,
    nodes: usize,
    location: Option<std::path::PathBuf>,
) -> String {
    let engine = Engine::new_tripletrail();
    let mut ttl = PREFIXES.to_owned();
    for i in 0..nodes {
        ttl += &format!("ex:n{i} a ex:Node .\n");
        for j in 0..nodes {
            ttl += &format!("ex:n{i} ex:p ex:n{j} .\n");
        }
    }
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            timeout,
            location,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn validate(base: &str, shapes: &str) -> (u16, String) {
    let answer = ureq::post(&format!("{base}/kg/shacl"))
        .set("Content-Type", "text/turtle")
        .send_string(shapes);
    match answer {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

fn running(base: &str) -> u64 {
    let stats = ureq::get(&format!("{base}/$/stats/kg"))
        .set("Authorization", "Bearer t")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
    stats["datasets"]["/kg"]["running"].as_u64().unwrap()
}

fn wait_for(base: &str, n: u64, limit: Duration) {
    let started = Instant::now();
    while running(base) != n {
        assert!(started.elapsed() < limit, "{} run, not {n}", running(base));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_validation_stops_at_the_timeout() {
    let base = server(Some(Duration::from_secs(1)), NODES);
    let started = Instant::now();
    let (status, body) = validate(&base, &slow());
    assert_eq!(status, 503, "{body}");
    assert!(started.elapsed() < Duration::from_secs(5));
    wait_for(&base, 0, Duration::from_secs(1));
}

#[test]
fn validations_stop_when_their_clients_go_away() {
    let base = server(None, NODES);
    let slow = slow();
    let clients: Vec<TcpStream> = (0..3)
        .map(|_| {
            let mut client = TcpStream::connect(base.strip_prefix("http://").unwrap()).unwrap();
            write!(
                client,
                "POST /kg/shacl HTTP/1.1\r\nHost: localhost\r\nContent-Type: text/turtle\r\n\
                 Content-Length: {}\r\n\r\n{slow}",
                slow.len()
            )
            .unwrap();
            client
        })
        .collect();
    wait_for(&base, 3, Duration::from_secs(10));
    drop(clients);
    wait_for(&base, 0, Duration::from_secs(5));
    let ask = ureq::get(&format!("{base}/kg/query"))
        .query("query", "ASK {}")
        .call()
        .unwrap();
    assert_eq!(ask.status(), 200);
}

#[test]
fn shapes_that_share_nested_shapes_are_answered() {
    let base = server(Some(Duration::from_secs(60)), 2);
    for link in ["sh:and", "sh:or", "sh:xone"] {
        let mut shapes = format!("{PREFIXES} ex:S0 sh:targetNode ex:n1 .\n");
        for i in 0..60 {
            shapes += &format!(
                "ex:S{i} a sh:NodeShape ; {link} ( ex:S{0} ex:S{0} ) .\n",
                i + 1
            );
        }
        shapes += "ex:S60 a sh:NodeShape ; sh:nodeKind sh:IRI .";
        let (status, body) = validate(&base, &shapes);
        assert_eq!(status, 200, "{link}: {body}");
        // Exactly one of two that both conform is none.
        assert_eq!(body.contains("true"), link != "sh:xone", "{link}: {body}");
    }
}

#[test]
fn the_check_of_a_record_stops_at_the_timeout() {
    let dir = tripletrail_testdir::tempdir("validation-limits");
    let base = server_in(Some(Duration::from_secs(60)), 300, Some(dir.join("data")));
    let shape = format!(
        "{PREFIXES} @prefix tts: <http://w3id.org/tripletrail/shapes#> . \
         ex:S a sh:NodeShape ; sh:targetClass ex:Node ; tts:key \"Node\" ; \
         sh:property [ sh:path ex:p ; sh:qualifiedValueShape ex:S ; sh:qualifiedMaxCount 0 ] , \
         [ sh:path ex:name ; sh:maxCount 1 ] ."
    );
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Node.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(&shape)
        .unwrap();
    let patch = |query: &str| {
        let record = "http%3A%2F%2Fexample.com%2Fn1";
        let answer = ureq::request("PATCH", &format!("{base}/kg/api/v1/Node/{record}?{query}"))
            .set("Content-Type", "application/merge-patch+json")
            .send_string("{\"name\": \"one\"}");
        match answer {
            Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    let started = Instant::now();
    let (status, body) = patch("timeout=1");
    assert_eq!(status, 503, "{body}");
    assert!(started.elapsed() < Duration::from_secs(20));
    // Nothing was written.
    let ask = ureq::get(&format!("{base}/kg/query"))
        .query("query", "ASK { ?s <http://example.com/name> ?o }")
        .set("Accept", "application/sparql-results+json")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(ask.contains("false"), "{ask}");
}
