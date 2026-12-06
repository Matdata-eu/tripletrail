//! A `tripletrail serve` started on a port of its own choosing (#1067): the test passes
//! `--bind 127.0.0.1:0` and reads the port from the server's `listening on` line. A port picked
//! by the test beforehand (bind port 0, drop the listener, pass the number) could be taken by
//! another test's server in between, and the test would then talk to that one.
//!
//! In a test file: `#[path = "support/listening.rs"] mod listening;`.

#![allow(dead_code, reason = "each test file uses some of it")]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

/// A server started by [`spawn`].
pub struct Listening {
    pub child: Child,
    /// The port it listens on.
    pub port: u16,
    /// Every line of its standard error, the `listening on` line too, as they come.
    pub lines: Receiver<String>,
}

impl Listening {
    /// `http://127.0.0.1:{port}`.
    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

/// Starts `command`, a `tripletrail serve` whose arguments include `--bind 127.0.0.1:0`, with
/// its standard error piped, and waits up to a minute for the line that says where it listens.
/// Its standard error is read to the end whether or not `lines` is, so that it never blocks
/// on a full pipe.
pub fn spawn(command: &mut Command) -> Listening {
    let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (send, lines) = mpsc::channel();
    let (found, port) = mpsc::channel();
    std::thread::spawn(move || {
        let mut found = Some(found);
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(p) = found.as_ref().and_then(|_| port_of(&line)) {
                let _ = found.take().map(|f| f.send(p));
            }
            let _ = send.send(line);
        }
    });
    match port.recv_timeout(Duration::from_secs(60)) {
        Ok(port) => Listening { child, port, lines },
        Err(e) => {
            let _ = child.kill();
            let said: Vec<String> = lines.try_iter().collect();
            panic!(
                "the server said nowhere it listens ({e}): {}",
                said.join("\n")
            );
        }
    }
}

/// The port of a `listening on http://127.0.0.1:N/ …` line.
fn port_of(line: &str) -> Option<u16> {
    let rest = line.strip_prefix("listening on ")?;
    let address = rest.split("://").nth(1)?.split('/').next()?;
    address.rsplit_once(':')?.1.parse().ok()
}
