//! Clients that are slow to send their request or to take their answer hold up nobody else, and
//! are cut off once nothing useful comes of them.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// The workers of these servers.
const THREADS: usize = 2;

fn server(idle: Duration) -> String {
    let engine = Engine::new_tripletrail();
    let data: String = (0..3000)
        .map(|i| format!("<http://example.com/s{i}> <http://example.com/p> {i} .\n"))
        .collect();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    serve(engine, idle, None)
}

fn serve(engine: Engine, idle: Duration, timeout: Option<Duration>) -> String {
    let options = Options {
        threads: THREADS,
        keep_alive_timeout: Some(idle),
        timeout,
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", vec![("kg".to_owned(), engine)], options).unwrap();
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

fn post(service: &str, length: usize) -> String {
    format!(
        "POST /kg/{service} HTTP/1.1\r\nHost: localhost\r\n\
         Content-Type: application/sparql-{service}\r\nContent-Length: {length}\r\n\r\n"
    )
}

/// The requests of the dataset running now.
fn running(base: &str) -> u64 {
    let stats = ureq::get(&format!("{base}/$/stats/kg"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
    stats["datasets"]["/kg"]["running"].as_u64().unwrap()
}

/// A read and a write are answered soon.
fn others_are_answered(base: &str) {
    let started = Instant::now();
    for (service, text) in [
        ("query", "ASK {}"),
        ("update", "INSERT DATA { <urn:a> <urn:b> 1 }"),
    ] {
        let answer = ureq::post(&format!("{base}/kg/{service}"))
            .timeout(Duration::from_secs(10))
            .set("Content-Type", &format!("application/sparql-{service}"))
            .send_string(text)
            .unwrap();
        assert!(answer.status() < 300, "{service}");
    }
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
}

/// Sends a space now and then on each of `clients`, until all are cut off; how long that took.
fn drip(clients: &mut Vec<TcpStream>) -> Duration {
    let started = Instant::now();
    while !clients.is_empty() {
        assert!(started.elapsed() < Duration::from_secs(20), "not cut off");
        std::thread::sleep(Duration::from_millis(100));
        clients.retain_mut(|c| c.write_all(b" ").is_ok());
    }
    started.elapsed()
}

#[test]
fn slow_bodies_hold_up_nobody_and_are_given_up() {
    let base = server(Duration::from_secs(3));
    let mut clients: Vec<_> = ["query", "update"]
        .iter()
        .flat_map(|service| (0..THREADS + 2).map(move |_| service))
        .map(|service| send(&base, &post(service, 100_000)))
        .collect();
    let mut one = clients[0].try_clone().unwrap();
    let dripping = std::thread::spawn(move || drip(&mut clients));
    std::thread::sleep(Duration::from_millis(500));
    others_are_answered(&base);
    let took = dripping.join().unwrap();
    assert!(took > Duration::from_secs(2), "{took:?}");
    let mut answer = String::new();
    // The connection may be reset after the answer, with bytes of the body on their way.
    let _ = one.read_to_string(&mut answer);
    assert!(
        answer.is_empty() || answer.starts_with("HTTP/1.1 408 "),
        "{answer}"
    );
    others_are_answered(&base);
}

/// A body that takes much longer than the limit is read whole, as long as it keeps coming.
#[test]
fn a_steady_body_is_read_whole() {
    let base = server(Duration::from_secs(1));
    let query = format!("ASK {{}}{}", " ".repeat(30_000));
    let mut client = send(&base, &post("query", query.len()));
    for part in query.as_bytes().chunks(1000) {
        client.write_all(part).unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut answer = [0; 15];
    client.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"HTTP/1.1 200 OK");
}

/// Far more clients than a server has threads for answers, each sending its body steadily: to
/// be read, and to be dropped after an error (enterprise #281).
#[test]
fn many_steady_bodies_hold_up_nobody() {
    let base = server(Duration::from_secs(5));
    let unread = post("query", 1_000_000).replace("/kg/", "/none/");
    for request in [
        post("query", 1_000_000),
        post("update", 1_000_000),
        unread,
        post("query", 1_000_000).replace("\r\n\r\n", "\r\nExpect: 100-continue\r\n\r\n"),
    ] {
        let mut clients: Vec<_> = (0..200).map(|_| send(&base, &request)).collect();
        for round in 0..20 {
            for client in &mut clients {
                client.write_all(&[b' '; 60]).unwrap();
            }
            std::thread::sleep(Duration::from_millis(100));
            if round % 5 == 4 {
                others_are_answered(&base);
            }
        }
    }
    others_are_answered(&base);
}

/// Nine million rows, far more than the buffers of a connection hold.
const LARGE: &str = "GET /kg/query?query=SELECT%20*%20%7B%3Fa%20%3Chttp%3A%2F%2Fexample.com%2Fp%3E%20%3Fx\
                     %20.%20%3Fb%20%3Chttp%3A%2F%2Fexample.com%2Fp%3E%20%3Fy%7D HTTP/1.1\r\n\
                     Host: localhost\r\n\r\n";

#[test]
fn unread_answers_hold_up_nobody_and_are_cut_off() {
    let base = server(Duration::from_secs(3));
    let mut clients: Vec<_> = (0..THREADS + 2).map(|_| send(&base, LARGE)).collect();
    std::thread::sleep(Duration::from_millis(500));
    others_are_answered(&base);
    assert!(running(&base) >= clients.len() as u64);
    // The buffers of the connections fill, then nothing is taken for longer than the limit.
    let started = Instant::now();
    while running(&base) > 0 {
        assert!(started.elapsed() < Duration::from_secs(60), "not cut off");
        std::thread::sleep(Duration::from_millis(200));
    }
    // What was sent ends without the last piece of a whole answer.
    let mut answer = Vec::new();
    let _ = clients[0].read_to_end(&mut answer);
    assert!(answer.starts_with(b"HTTP/1.1 200 OK"));
    assert!(!answer.ends_with(b"0\r\n\r\n"));
}

/// A client that keeps reading, slowly, gets on for longer than the limit, and holds up nobody.
#[test]
fn a_steady_reader_is_not_cut_off() {
    let base = server(Duration::from_secs(1));
    let mut clients: Vec<_> = (0..THREADS + 2).map(|_| send(&base, LARGE)).collect();
    let mut buffer = vec![0; 1 << 17];
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(4) {
        for client in &mut clients {
            client.read_exact(&mut buffer).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    others_are_answered(&base);
}

/// A request line or header without an end is refused.
#[test]
fn endless_headers_are_refused() {
    let base = server(Duration::from_secs(5));
    for start in ["GET /", "GET / HTTP/1.1\r\nX: "] {
        let mut client = send(&base, start);
        let part = [b'a'; 1 << 16];
        let mut sent = 0;
        while client.write_all(&part).is_ok() {
            sent += part.len();
            assert!(sent < 64 << 20, "{start}: not refused");
        }
    }
    others_are_answered(&base);
}

/// A client of HTTP/1.0 is told the length of an answer first, so it gets a whole one, of a
/// bounded size, or a 503.
#[test]
fn a_client_of_http_1_0_gets_whole_answers_of_a_bounded_size() {
    let base = server(Duration::from_secs(5));
    let ask = |version: &str, parameters: &str, query: &str| {
        let head = format!(
            "POST /kg/query{parameters} HTTP/{version}\r\nHost: localhost\r\nAccept: text/csv\r\n\
             Connection: close\r\nTE: identity\r\nContent-Type: application/sparql-query\r\n\
             Content-Length: {}\r\n\r\n{query}",
            query.len()
        );
        let mut answer = String::new();
        // Of an answer that is cut off, what came before that.
        let _ = send(&base, &head).take(1 << 20).read_to_string(&mut answer);
        let (head, body) = answer.split_once("\r\n\r\n").expect("an answer");
        (head.to_owned(), body.to_owned())
    };
    let rows = "?a <http://example.com/p> ?x . ?b <http://example.com/p> ?y";
    let (head, body) = ask("1.0", "", "SELECT ?x { ?a <http://example.com/p> ?x }");
    assert!(head.starts_with("HTTP/1.0 200"), "{head}");
    assert!(
        head.contains(&format!("Content-Length: {}", body.len())),
        "{head}"
    );
    assert_eq!(body.lines().count(), 3001);
    // 9,000,000 rows of two IRIs.
    let (head, body) = ask("1.0", "", &format!("SELECT ?a ?b {{ {rows} }}"));
    assert!(head.starts_with("HTTP/1.0 503"), "{head}");
    assert!(body.contains("HTTP/1.1"), "{body}");
    // Stopped by the timeout after its first rows.
    let slow =
        format!("SELECT ?x {{ {rows} . ?c <http://example.com/p> ?z FILTER(?x + ?y + ?z < 40) }}");
    let (head, body) = ask("1.0", "?timeout=1", &slow);
    assert!(head.starts_with("HTTP/1.0 503"), "{head}");
    assert!(body.contains("timeout"), "{body}");
    // Over HTTP/1.1 it comes in chunks as it is made, also to a client that asks for none.
    let (head, _) = ask("1.1", "", &format!("SELECT ?a ?b {{ {rows} }}"));
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(head.contains("Transfer-Encoding: chunked"), "{head}");
}

/// A client that keeps reading, slowly, holds its answer no longer than the query's timeout,
/// also when every row was found before the answer began (enterprise #319).
#[test]
fn an_answer_ends_at_the_timeout_of_its_query() {
    let engine = Engine::new_tripletrail();
    let data: String = (0..300_000)
        .map(|i| format!("<http://example.com/s{i}> <http://example.com/p> {i} .\n"))
        .collect();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let timeout = Duration::from_secs(5);
    let base = serve(engine, Duration::from_secs(30), Some(timeout));
    let queries = [
        "CONSTRUCT%20%7B%3Fs%20%3Fp%20%3Fo%7D%20%7B%3Fs%20%3Fp%20%3Fo%7D",
        "SELECT%20*%20%7B%3Fs%20%3Fp%20%3Fo%7D",
    ];
    let mut clients = queries.map(|q| {
        send(
            &base,
            &format!("GET /kg/query?query={q} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        )
    });
    let mut answers = queries.map(|_| Vec::new());
    let mut buffer = vec![0; 1 << 16];
    let started = Instant::now();
    while started.elapsed() < timeout + Duration::from_secs(1) {
        for (client, answer) in clients.iter_mut().zip(&mut answers) {
            let n = client.read(&mut buffer).unwrap_or(0);
            answer.extend_from_slice(&buffer[..n]);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // No request is left, and what was sent ends without the last piece of a whole answer.
    let ended = Instant::now();
    for (client, answer) in clients.iter_mut().zip(&mut answers) {
        let _ = client.read_to_end(answer);
        assert!(answer.starts_with(b"HTTP/1.1 200 OK"));
        assert!(!answer.ends_with(b"0\r\n\r\n"));
    }
    assert!(ended.elapsed() < Duration::from_secs(10));
    assert_eq!(running(&base), 0);
}
