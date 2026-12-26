//! What a server answers while all its workers are busy: the health checks, and what replicas
//! ask their leader, never wait for a worker.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Counts for minutes, unless the server's timeout ends it.
const SLOW: &str = "SELECT (COUNT(*) AS ?n) WHERE { ?a ?p ?b . ?c ?q ?d . ?e ?r ?f . ?g ?s ?h . \
                    ?i ?t ?j . FILTER(?a != ?c && ?e != ?g && ?i != ?b) }";

/// The workers of these servers.
const THREADS: usize = 2;

fn options() -> Options {
    Options {
        threads: THREADS,
        admin_token: Some("t".to_owned()),
        timeout: Some(Duration::from_secs(12)),
        ..Options::default()
    }
}

fn data() -> String {
    (0..400)
        .map(|i| format!("<http://example.com/s{i}> <http://example.com/p> {i} .\n"))
        .collect()
}

fn server() -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    let server = Server::bind("127.0.0.1:0", vec![("kg".to_owned(), engine)], options()).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn send(base: &str, request: &str) -> TcpStream {
    let mut client = TcpStream::connect(base.strip_prefix("http://").unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    client.write_all(request.as_bytes()).unwrap();
    client
}

/// More slow queries on `dataset` than the server has workers, and the clients that wait.
fn keep_busy(base: &str, dataset: &str) -> Vec<TcpStream> {
    let clients = (0..THREADS + 2)
        .map(|_| {
            send(
                base,
                &format!(
                    "POST /{dataset}/query HTTP/1.1\r\nHost: localhost\r\n\
                     Content-Type: application/sparql-query\r\nContent-Length: {}\r\n\r\n{SLOW}",
                    SLOW.len()
                ),
            )
        })
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    // A read of the dataset waits: the workers are busy.
    let read = ureq::get(&format!("{base}/{dataset}/query?query=ASK%7B%7D"))
        .timeout(Duration::from_secs(1))
        .call();
    assert!(read.is_err(), "the workers are not busy: {read:?}");
    clients
}

/// The status line of an answer, which has to come well before a slow query ends.
fn quick(what: &str, ask: impl FnOnce() -> u16) {
    let started = Instant::now();
    assert_eq!(ask(), 200, "{what}");
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "{what} took {took:?}");
}

#[test]
fn health_checks_answer_while_the_workers_are_busy() {
    let base = server();
    let _clients = keep_busy(&base, "kg");
    for path in ["/$/ping", "/$/ready?report", "/$/role/kg", "//$/ping?x=1"] {
        quick(path, || {
            ureq::get(&format!("{base}{path}")).call().unwrap().status()
        });
    }
    quick("HEAD /$/ping", || {
        ureq::head(&format!("{base}/$/ping"))
            .call()
            .unwrap()
            .status()
    });
}

/// Connections that ask for a health check and never finish it, or ask for many at once, hold
/// up no other.
#[test]
fn health_checks_do_not_wait_for_one_another() {
    let base = server();
    let _unfinished: Vec<_> = (0..40)
        .map(|_| {
            send(
                &base,
                "GET /$/ping HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1000\r\n\r\n",
            )
        })
        .collect();
    let _pipelined = send(
        &base,
        &"GET /$/ping HTTP/1.1\r\nHost: localhost\r\n\r\n".repeat(5_000),
    );
    quick("/$/ping", || {
        ureq::get(&format!("{base}/$/ping"))
            .call()
            .unwrap()
            .status()
    });
}

/// Pipelined requests are answered one after the other, in their order, whichever thread
/// answers them.
#[test]
fn pipelined_requests_are_answered_in_order() {
    let base = server();
    let ask = "GET /kg/query?query=ASK%7B%7D HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let ping = "GET /$/ping HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let last = "GET /$/ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    let mut client = send(&base, &format!("{ask}{ping}{ask}{ping}{ask}{last}"));
    let mut text = String::new();
    client.read_to_string(&mut text).unwrap();
    let order: Vec<_> = text
        .split("HTTP/1.1 200 OK")
        .skip(1)
        .map(|answer| answer.contains("boolean"))
        .collect();
    assert_eq!(order, [true, false, true, false, true, false], "{text}");
}

/// A request that offers to change to another protocol is answered in this one, as RFC 9110
/// (7.8) lets a server do, and its connection goes on.
#[test]
fn an_offer_to_upgrade_is_answered_as_any_request() {
    let base = server();
    let query = "ASK { ?s ?p ?o }";
    let offer = "Connection: Upgrade, HTTP2-Settings\r\nUpgrade: h2c\r\nHTTP2-Settings: AAMAAABk";
    let by_length = format!(
        "POST /kg/query HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/sparql-query\r\n\
         {offer}\r\nContent-Length: {}\r\n\r\n{query}",
        query.len()
    );
    let in_chunks = format!(
        "POST /kg/query HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/sparql-query\r\n\
         {offer}\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{query}\r\n0\r\n\r\n",
        query.len()
    );
    let last = "GET /$/ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    let started = Instant::now();
    let mut client = send(&base, &format!("{by_length}{in_chunks}{last}"));
    let mut text = String::new();
    client.read_to_string(&mut text).unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(text.matches("HTTP/1.1 200 OK").count(), 3, "{text}");
    assert_eq!(text.matches("true").count(), 2, "{text}");
    // Only the last answer says that the connection closes.
    assert_eq!(text.matches("Connection: close").count(), 1, "{text}");
}

/// Reads that hold every worker of a leader do not hold up a write that waits for its replica.
#[cfg(feature = "replication")]
#[test]
fn a_write_gets_its_replica_while_the_workers_are_busy() {
    let dir = tripletrail_testdir::tempdir("busy-workers-replica");
    let bind = |name: &str, sync_replicas| {
        Server::bind(
            "127.0.0.1:0",
            Vec::new(),
            Options {
                location: Some(dir.join(name)),
                sync_replicas,
                sync_timeout: Duration::from_secs(9),
                ..options()
            },
        )
        .unwrap()
    };
    let server = bind("leader", 1);
    let leader = format!("http://{}", server.address());
    server.spawn();
    ureq::post(&format!("{leader}/$/datasets"))
        .set("Authorization", "Bearer t")
        .send_form(&[("dbName", "ds"), ("dbType", "disk")])
        .unwrap();
    let replica = bind("replica", 0);
    let handle = replica.handle();
    let running = std::thread::spawn(move || replica.run_until_stopped());
    let follow = tripletrail_server::Follow::parse(
        &format!("rep={leader}/ds"),
        Some("t".to_owned()),
        Duration::from_millis(200),
    )
    .unwrap();
    tripletrail_server::follow(&handle, &dir.join("replica"), follow).unwrap();
    let write = |update: &str| {
        let started = Instant::now();
        let held = ureq::post(&format!("{leader}/ds/update"))
            .set("Content-Type", "application/sparql-update")
            .send_string(update)
            .unwrap()
            .header("TripleTrail-Replicas")
            .map(str::to_owned);
        (held.unwrap_or_default(), started.elapsed())
    };
    write(&format!("INSERT DATA {{ {} }}", data()));
    let deadline = Instant::now() + Duration::from_secs(30);
    while write("INSERT DATA { <http://example.com/a> <http://example.com/p> 1 }").0 != "1" {
        assert!(Instant::now() < deadline, "no replica holds the write");
        std::thread::sleep(Duration::from_millis(50));
    }
    let _clients = keep_busy(&leader, "ds");
    let (held, took) = write("INSERT DATA { <http://example.com/b> <http://example.com/p> 2 }");
    assert_eq!(held, "1");
    assert!(took < Duration::from_secs(3), "the write took {took:?}");
    handle.stop();
    running.join().unwrap();
}

/// The body of a request answered without reading it is dropped, and the connection takes the
/// next request.
#[test]
fn the_request_after_an_unread_body_is_answered() {
    let base = server();
    let body = " ".repeat(50_000);
    let mut client = send(
        &base,
        &format!(
            "POST /nothing/query HTTP/1.1\r\nHost: localhost\r\n\
             Content-Type: application/sparql-query\r\nContent-Length: {}\r\n\r\n{body}\
             GET /$/ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            body.len()
        ),
    );
    let mut text = String::new();
    client.read_to_string(&mut text).unwrap();
    assert!(text.starts_with("HTTP/1.1 4"), "{text}");
    assert!(text.contains("HTTP/1.1 200 OK"), "{text}");
}

/// The sub-selects of the built-in services stop at the timeout, so that more of them than
/// there are workers hold up other queries no longer than that.
#[test]
fn slow_sub_selects_of_services_free_their_workers_at_the_timeout() {
    let base = server();
    let rows = "?a ?p ?b . ?c ?q ?d . ?e ?r ?f . ?g ?s ?h . ?i ?t ?j . \
                FILTER(CONCAT(STR(?a), STR(?d), STR(?e), STR(?h), STR(?i)) = \"\")";
    let ns = "http://w3id.org/tripletrail";
    let services = [
        format!(
            "[] <{ns}/pgr#function> <{ns}/pgr#pgr_dijkstra> ; <{ns}/pgr#start_vid> <urn:a> ; \
             <{ns}/pgr#end_vid> <urn:b> ; <{ns}/pgr#seq> ?x . \
             {{ SELECT (?a AS ?id) (?a AS ?source) (?c AS ?target) {{ {rows} }} }}"
        ),
        format!(
            "[] <{ns}/st#function> <{ns}/st#ST_Dump> ; <{ns}/st#geom> ?x . \
             {{ SELECT ?a (STR(?b) AS ?geom) {{ {rows} }} }}"
        ),
        format!("[] <{ns}/window#rowNumber> ?x . {{ SELECT ?a ?b {{ {rows} }} }}"),
        format!(
            "[] <{ns}/path#source> <urn:a> ; <{ns}/path#end> ?x . \
             {{ SELECT ?a ?c {{ {rows} }} }}"
        ),
    ];
    for (name, body) in ["pgr", "st", "window", "path"].iter().zip(services) {
        let query = format!("SELECT ?x {{ SERVICE <{ns}/{name}> {{ {body} }} }}");
        let started = Instant::now();
        let mut clients: Vec<_> = (0..THREADS)
            .map(|_| {
                send(
                    &base,
                    &format!(
                        "POST /kg/query?timeout=2 HTTP/1.1\r\nHost: localhost\r\n\
                         Connection: close\r\nContent-Type: application/sparql-query\r\n\
                         Content-Length: {}\r\n\r\n{query}",
                        query.len()
                    ),
                )
            })
            .collect();
        std::thread::sleep(Duration::from_millis(300));
        let read = ureq::get(&format!("{base}/kg/query?query=ASK%7B%7D")).call();
        assert_eq!(read.unwrap().status(), 200, "{name}");
        let took = started.elapsed();
        assert!(took < Duration::from_secs(6), "{name}: {took:?}");
        for client in &mut clients {
            let mut answer = String::new();
            client.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 503 "), "{name}: {answer}");
        }
    }
}
