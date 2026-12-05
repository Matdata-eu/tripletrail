//! The server keeps accepting connections when it runs out of file descriptors, or of threads
//! (#1035).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// A connection whose thread cannot be started is dropped, and the pool that runs the
/// connections goes on: its lock is not poisoned and the next connections run.
#[test]
fn a_thread_that_cannot_start_drops_only_its_connection() {
    assert!(tiny_http::pool_survives_a_failed_thread());
}

/// Whether the server answers a request on a new connection.
fn answers(port: u16) -> bool {
    let Ok(mut c) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    c.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let request =
        format!("GET /$/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if c.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    c.read_to_string(&mut reply).is_ok() && reply.starts_with("HTTP/1.1 200")
}

#[cfg(unix)]
#[test]
fn accepting_goes_on_after_running_out_of_file_descriptors() {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut command = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
    command
        .args(["serve", "--bind", &format!("127.0.0.1:{port}")])
        .args(["--dataset", "ds"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // A hard limit of 128 open files, so that the soft limit cannot be raised past it.
    unsafe {
        command.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 128,
                rlim_max: 128,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !answers(port) {
        assert!(Instant::now() < deadline, "the server did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    // More idle connections than 128 descriptors allow: some are not set up.
    let held: Vec<TcpStream> = (0..120)
        .filter_map(|_| TcpStream::connect(("127.0.0.1", port)).ok())
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    drop(held);
    // Once they are closed, the server answers again.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !answers(port) {
        assert!(
            Instant::now() < deadline,
            "the server stopped accepting connections"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    child.kill().ok();
    let mut log = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut log)
        .unwrap();
    child.wait().ok();
    assert!(log.contains("open file limit: 128"), "{log}");
    assert!(
        log.contains("the open file limit is reached"),
        "no report of the dropped connections: {log}"
    );
}
