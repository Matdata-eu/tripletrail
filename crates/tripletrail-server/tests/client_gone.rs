//! A query ends when its client goes away, on every path that runs one, and an update then
//! writes everything or nothing. Before, it ran to its end or its timeout with no client left
//! to answer.
#![cfg(target_os = "linux")]

use std::io::Write;
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Takes minutes, and matches nothing.
const JOINS: &str = "?a ?p ?b . ?c ?q ?d . ?e ?r ?f . ?g ?s ?h . ?i ?t ?j . \
                     FILTER(CONCAT(STR(?a), STR(?d), STR(?e), STR(?h), STR(?i)) = \"\")";

fn server() -> String {
    let engine = Engine::new_tripletrail();
    let ttl: String = (0..400)
        .map(|i| format!("<http://example.com/s{i}> <http://example.com/p> {i} .\n"))
        .collect();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            // Only the client's leaving ends the slow ones.
            timeout: None,
            mcp: true,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn encoded(text: &str) -> String {
    form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

/// The requests of the dataset running now.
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

fn wait_for(what: &str, base: &str, n: u64) {
    let started = Instant::now();
    while running(base) != n {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{what}: {} requests run, not {n}",
            running(base)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn send(base: &str, head: &str, body: &str) -> TcpStream {
    let mut client = TcpStream::connect(base.strip_prefix("http://").unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        client,
        "{head}\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    client
}

fn count(base: &str, pattern: &str) -> u64 {
    let answer = ureq::get(&format!("{base}/kg/query"))
        .query(
            "query",
            &format!("SELECT (COUNT(*) AS ?n) WHERE {{ {pattern} }}"),
        )
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
    answer["results"]["bindings"][0]["n"]["value"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn a_query_stops_when_its_client_goes_away() {
    let base = server();
    let slow = format!("SELECT (COUNT(*) AS ?n) WHERE {{ {JOINS} }}");
    let ask = format!("ASK {{ {JOINS} }}");
    let form = "Content-Type: application/x-www-form-urlencoded";
    let json = "Content-Type: application/json";
    let update = format!("INSERT {{ ?a <http://example.com/new> ?b }} WHERE {{ {JOINS} }}");
    let tool = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "sparql_query", "arguments": { "query": slow } }
    });
    // Its time goes to the edge sub-select of a routing call.
    let route = format!(
        "PREFIX tt: <http://w3id.org/tripletrail/fn#> PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
         SELECT ?seq {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
           [] tt:function pgr:pgr_dijkstra ; pgr:start_vid <http://example.com/s1> ;
              pgr:end_vid <http://example.com/s2> ; pgr:seq ?seq .
           {{ SELECT (?a AS ?id) (?a AS ?source) (?c AS ?target) {{ {JOINS} }} }} }} }}"
    );
    let cases: Vec<(&str, String, String)> = vec![
        (
            "routing",
            "POST /kg/query HTTP/1.1\r\nContent-Type: application/sparql-query".to_owned(),
            route,
        ),
        (
            "GET query",
            format!("GET /kg/query?query={} HTTP/1.1", encoded(&slow)),
            String::new(),
        ),
        (
            "GET sparql",
            format!("GET /kg/sparql?query={} HTTP/1.1", encoded(&ask)),
            String::new(),
        ),
        (
            "POST query",
            "POST /kg/query HTTP/1.1\r\nContent-Type: application/sparql-query".to_owned(),
            slow.clone(),
        ),
        (
            "POST form",
            format!("POST /kg/sparql HTTP/1.1\r\n{form}"),
            format!("query={}", encoded(&slow)),
        ),
        (
            "HTTP/1.0",
            "POST /kg/query HTTP/1.0\r\nContent-Type: application/sparql-query".to_owned(),
            slow.clone(),
        ),
        (
            "explain",
            format!("GET /kg/explain?query={} HTTP/1.1", encoded(&slow)),
            String::new(),
        ),
        (
            "RDF4J",
            format!("GET /repositories/kg?query={} HTTP/1.1", encoded(&slow)),
            String::new(),
        ),
        (
            "MCP",
            format!("POST /kg/mcp HTTP/1.1\r\n{json}"),
            tool.to_string(),
        ),
        (
            "update",
            "POST /kg/update HTTP/1.1\r\nContent-Type: application/sparql-update".to_owned(),
            update.clone(),
        ),
        (
            "update form",
            format!("POST /kg HTTP/1.1\r\n{form}"),
            format!("update={}", encoded(&update)),
        ),
    ];
    for (what, head, body) in &cases {
        let client = send(&base, head, body);
        wait_for(what, &base, 1);
        // Longer than the server takes to see that a client left.
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(running(&base), 1, "{what} ended with its client there");
        drop(client);
        wait_for(what, &base, 0);
    }
    assert_eq!(count(&base, "?s <http://example.com/new> ?o"), 0);
}

/// A client that closes only its sending side while it waits is taken for one that left: until
/// the answer is written the server cannot tell the two apart. Its query stops, and it reads
/// why.
#[test]
fn a_client_that_closes_its_sending_side_counts_as_gone() {
    use std::io::Read;
    let base = server();
    let mut client = send(
        &base,
        "POST /kg/query HTTP/1.1\r\nContent-Type: application/sparql-query",
        &format!("ASK {{ {JOINS} }}"),
    );
    wait_for("the query", &base, 1);
    client.shutdown(std::net::Shutdown::Write).unwrap();
    wait_for("the query", &base, 0);
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 503 "), "{answer}");
    assert!(answer.contains("closed the connection"), "{answer}");
}

/// An update whose client leaves at any moment writes all of it or nothing, and the dataset
/// goes on taking writes.
#[test]
fn an_update_writes_all_or_nothing_when_its_client_goes_away() {
    let base = server();
    for round in 0..12_u64 {
        let new = format!("http://example.com/round{round}");
        let update =
            format!("INSERT {{ ?a <{new}> ?d }} WHERE {{ ?a ?p ?b . ?c ?q ?d FILTER(?b < 100) }}");
        let client = send(
            &base,
            "POST /kg/update HTTP/1.1\r\nContent-Type: application/sparql-update",
            &update,
        );
        std::thread::sleep(Duration::from_millis(round * 25));
        drop(client);
        wait_for("the update", &base, 0);
        let written = count(&base, &format!("?s <{new}> ?o"));
        assert!(written == 0 || written >= 40_000, "{written} written");
        ureq::post(&format!("{base}/kg/update"))
            .set("Content-Type", "application/sparql-update")
            .send_string(&format!("DELETE WHERE {{ ?s <{new}> ?o }}"))
            .unwrap();
    }
}
