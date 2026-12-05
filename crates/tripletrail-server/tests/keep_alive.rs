//! A connection that sends nothing for `--keep-alive-timeout` is closed, so that it gives back
//! its thread (#1037).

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
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let child = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .args(["serve", "--bind", &format!("127.0.0.1:{port}")])
        .args(["--dataset", "ds", "--keep-alive-timeout", keep_alive])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let serving = Serving(child);
    let deadline = Instant::now() + Duration::from_secs(30);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "the server did not start");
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
