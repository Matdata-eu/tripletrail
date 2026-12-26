//! Request bodies sent in chunks: read whole, refused when they are not valid, and never taken
//! for another request.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;
use tripletrail::Engine;
use tripletrail_server::{Options, Server};

fn server() -> String {
    let datasets = vec![("kg".to_owned(), Engine::new_tripletrail())];
    let server = Server::bind("127.0.0.1:0", datasets, Options::default()).unwrap();
    let address = server.address().to_string();
    server.spawn();
    address
}

fn head(path: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/sparql-update\r\n\
         Transfer-Encoding: chunked\r\n\r\n"
    )
}

/// The first bytes of the answers to `request`, until the server closes or has nothing to add.
fn answers(address: &str, request: &str) -> String {
    let mut client = TcpStream::connect(address).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    // The server may close before all of it is sent.
    let _ = client.write_all(request.as_bytes());
    let mut seen = Vec::new();
    let mut buf = [0; 4096];
    while let Ok(n @ 1..) = client.read(&mut buf) {
        seen.extend_from_slice(&buf[..n]);
    }
    String::from_utf8_lossy(&seen).into_owned()
}

fn triples(address: &str) -> String {
    ureq::get(&format!("http://{address}/kg/query"))
        .query("query", "SELECT (COUNT(*) AS ?n) { ?s ?p ?o }")
        .set("Accept", "text/csv")
        .call()
        .unwrap()
        .into_string()
        .unwrap()
        .replace("\r\n", " ")
}

fn chunk(text: &str) -> String {
    format!("{:x}\r\n{text}\r\n", text.len())
}

#[test]
fn bodies_in_chunks_are_read() {
    let address = server();
    // With an extension and a trailer, and another request after it on the connection.
    let request = format!(
        "{}{}5;a=b\r\n1 , 2\r\n{}0\r\nDigest: x\r\n\r\nGET /$/ping HTTP/1.1\r\nHost: localhost\r\n\r\n",
        head("/kg/update"),
        chunk("INSERT DATA { <urn:a> <urn:b> "),
        chunk(" }"),
    );
    let seen = answers(&address, &request);
    assert_eq!(seen.matches("HTTP/1.1 2").count(), 2, "{seen}");
    assert_eq!(triples(&address), "n 2 ");
    // As a client library sends them.
    ureq::post(&format!("http://{address}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send("INSERT DATA { <urn:a> <urn:b> 3 }".as_bytes())
        .unwrap();
    assert_eq!(triples(&address), "n 3 ");
}

#[test]
fn bodies_that_are_not_valid_are_refused() {
    let address = server();
    let update = chunk("INSERT DATA { <urn:a> <urn:b> 1 }");
    let next = "GET /$/ping HTTP/1.1\r\nHost: localhost\r\n\r\n";
    for rest in [
        "0".repeat(1 << 20),
        format!("1;{}", "x".repeat(1 << 20)),
        format!("0\r\nx: {}", "y".repeat(1 << 20)),
        format!("no\r\n{next}"),
        format!("{}{next}", "1\r\nab\r\n"),
    ] {
        let seen = answers(&address, &format!("{}{update}{rest}", head("/kg/update")));
        // The answer may be lost, with the rest of the body unread; no second one ever comes.
        assert!(
            seen.is_empty() || seen.starts_with("HTTP/1.1 400"),
            "{seen}"
        );
        assert!(seen.matches("HTTP/1.1").count() <= 1, "{seen}");
    }
    // One that is cut is no whole update either.
    let mut client = TcpStream::connect(&address).unwrap();
    write!(client, "{}{update}", head("/kg/update")).unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    let mut seen = String::new();
    client.read_to_string(&mut seen).unwrap();
    assert!(seen.starts_with("HTTP/1.1 400"), "{seen}");
    assert_eq!(triples(&address), "n 0 ");
}

#[test]
fn an_unread_body_is_not_another_request() {
    let address = server();
    // Refused before its body is read.
    let hidden = "POST /kg/update HTTP/1.1\r\nHost: localhost\r\n\
                  Content-Type: application/sparql-update\r\nContent-Length: 33\r\n\r\n\
                  INSERT DATA { <urn:a> <urn:b> 1 }";
    let request = format!("{}{}0\r\n\r\n", head("/nowhere/update"), chunk(hidden));
    let seen = answers(
        &address,
        &format!("{request}GET /$/ping HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert!(seen.starts_with("HTTP/1.1 404"), "{seen}");
    assert_eq!(seen.matches("HTTP/1.1").count(), 2, "{seen}");
    assert!(seen.contains("HTTP/1.1 200"), "{seen}");
    assert_eq!(triples(&address), "n 0 ");
}
