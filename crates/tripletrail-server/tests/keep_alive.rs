//! A connection that sends nothing for `--keep-alive-timeout` is closed, so that it gives back
//! its thread (#1037).

#[path = "support/listening.rs"]
mod listening;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Serving(Child);

impl Drop for Serving {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

fn serve(keep_alive: &str) -> (Serving, u16) {
    let started = listening::spawn(
        Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .args(["serve", "--bind", "127.0.0.1:0"])
            .args(["--dataset", "ds", "--keep-alive-timeout", keep_alive])
            .stdout(Stdio::null()),
    );
    let port = started.port;
    let serving = Serving(started.child);
    // Listening comes before the datasets are open: a query sent then is a 404 (#1067).
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ureq::get(&format!("http://127.0.0.1:{port}/$/ready"))
        .call()
        .is_ok_and(|r| r.status() == 200)
    {
        assert!(Instant::now() < deadline, "the server did not get ready");
        std::thread::sleep(Duration::from_millis(50));
    }
    (serving, port)
}

/// Sends a ping on a kept-alive connection and reads its whole answer.
fn ping(c: &mut BufReader<TcpStream>, port: u16) {
    let request = format!("GET /$/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    c.get_mut().write_all(request.as_bytes()).unwrap();
    let mut status = String::new();
    c.read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
    let mut length = 0;
    loop {
        let mut line = String::new();
        c.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    c.read_exact(&mut body).unwrap();
}

#[test]
fn an_idle_connection_is_closed_after_the_timeout() {
    let (_server, port) = serve("1");
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let mut c = BufReader::new(stream);
    ping(&mut c, port);
    // Within the timeout, the connection still answers.
    std::thread::sleep(Duration::from_millis(300));
    ping(&mut c, port);
    // Then the server closes it: the read ends, rather than waiting for the client's 10 s.
    let idle = Instant::now();
    let mut rest = Vec::new();
    let closed = c.read_to_end(&mut rest);
    assert!(
        closed.is_ok() || idle.elapsed() < Duration::from_secs(9),
        "{closed:?}"
    );
    assert!(rest.is_empty(), "{}", String::from_utf8_lossy(&rest));
    let waited = idle.elapsed();
    assert!(
        waited >= Duration::from_millis(800) && waited < Duration::from_secs(5),
        "closed after {waited:?}"
    );
}

#[test]
fn no_timeout_keeps_an_idle_connection_open() {
    let (_server, port) = serve("0");
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut c = BufReader::new(stream);
    ping(&mut c, port);
    std::thread::sleep(Duration::from_millis(1500));
    ping(&mut c, port);
}

/// An answer that takes longer than the timeout is sent whole, with its status, and the
/// query is not stopped: the timeout only ends the connection's wait for its next request.
#[test]
fn an_answer_slower_than_the_timeout_is_sent_whole() {
    let (_server, port) = serve("0.5");
    // 250³ rows, counted: seconds in a debug build.
    let values: Vec<String> = (1..=250).map(|i| i.to_string()).collect();
    let values = values.join(" ");
    let query = format!(
        "SELECT (COUNT(*) AS ?n) {{ VALUES ?a {{ {values} }} VALUES ?b {{ {values} }} \
         VALUES ?c {{ {values} }} FILTER(?a + ?b > ?c) }}"
    );
    let query: String = query
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(300))).ok();
    // A GET has no body, so the connection waits for its next request while this one runs.
    let request = format!(
        "GET /ds/query?query={query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/csv\r\n\r\n"
    );
    let started = Instant::now();
    stream.write_all(request.as_bytes()).unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    let took = started.elapsed();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(
        took > Duration::from_secs(1),
        "the query took {took:?}, not longer than the timeout: make it larger"
    );
    // Σ over a, b of the c below a + b, capped at 250.
    let expected: u64 = (1..=250u64)
        .flat_map(|a| (1..=250u64).map(move |b| (a + b - 1).min(250)))
        .sum();
    assert!(reply.contains(&format!("\n{expected}")), "{reply}");
}
