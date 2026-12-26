//! Ports for servers that a test starts itself, when the port has to be known beforehand: a
//! member that keeps its port through its restarts, or whose address the others are given.
//! A test that needs no such port uses `support/listening.rs`.
//!
//! In a test file: `#[path = "support/ports.rs"] mod ports;`.

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::net::TcpListener;
use std::sync::Mutex;

/// The ports that this test process was given.
static GIVEN: Mutex<Option<HashSet<u16>>> = Mutex::new(None);

/// A free port, never the same one twice in a process (#2181): the tests of a file run at the
/// same time, and the server that a port is for binds it later, or again after a restart.
///
/// It is below the ephemeral range (#912, #893): a port that `127.0.0.1:0` gave is free again
/// once it is returned, and a listener on `127.0.0.1:0`, or the local end of an outgoing
/// connection, could take it before the server binds it.
pub fn free_port() -> u16 {
    let mut given = GIVEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let given = given.get_or_insert_default();
    let random = RandomState::new();
    (0u32..1000)
        .map(|attempt| 20_000 + (random.hash_one(attempt) % 12_000) as u16)
        .find(|&port| {
            !given.contains(&port)
                && TcpListener::bind(("127.0.0.1", port)).is_ok()
                && given.insert(port)
        })
        .expect("a free port below the ephemeral range")
}
