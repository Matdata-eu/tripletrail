//! A map, tile, facet or OGC API request's end (#878): its queries stop when the request has
//! run for `--map-timeout`, or when its client closes the connection. Such a request used to run
//! to its end however long that took, with no client left to answer, holding a worker thread:
//! a few reloads of a slow map page took them all.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use tripletrail::oxigraph::sparql::CancellationToken;

use crate::HttpError;
use crate::threads::Deadline;

/// Not stopped, or stopped after `--map-timeout`.
const RUNNING: u8 = 0;
/// Stopped as its client closed the connection.
const GONE: u8 = 2;

/// How often the open connections of running requests are looked at.
const WATCH_EVERY: Duration = Duration::from_millis(250);

/// The end of one request: its queries run on engines whose tokens are children of this
/// one's ([`tripletrail::Engine::with_child_cancellation`]), so cancelling it stops them all.
pub(crate) struct Stop {
    token: CancellationToken,
    why: AtomicU8,
}

impl std::fmt::Debug for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stop")
            .field("stopped", &self.stopped())
            .finish()
    }
}

impl Stop {
    /// A request's end, after `limit` if there is one: keep the [`Deadline`] for as long as the
    /// request runs.
    pub(crate) fn new(limit: Option<Duration>) -> (Arc<Self>, Option<Deadline>) {
        let stop = Arc::new(Self {
            token: CancellationToken::new(),
            why: AtomicU8::new(RUNNING),
        });
        // The time limit cancels the token itself: `why` stays RUNNING, read as timed out.
        let deadline = limit.map(|limit| Deadline::after(limit, stop.token.clone()));
        (stop, deadline)
    }

    /// The token a query's engine is given (with a child of its own for a timeout of its own).
    pub(crate) fn token(&self) -> &CancellationToken {
        &self.token
    }

    /// Stops the request as its client went away.
    fn gone(&self) {
        let _ = self
            .why
            .compare_exchange(RUNNING, GONE, Ordering::AcqRel, Ordering::Acquire);
        self.token.cancel();
    }

    /// Whether the request was stopped.
    pub(crate) fn stopped(&self) -> bool {
        self.token.is_cancelled()
    }

    /// The answer of a request that was stopped: a 503 that says why, which no facet or index
    /// build takes for one query's timeout (it does not say [`crate::TIMED_OUT`]), so what they
    /// made is not kept short of what timed out.
    pub(crate) fn error(&self) -> Option<HttpError> {
        if !self.stopped() {
            return None;
        }
        Some(HttpError(
            503,
            match self.why.load(Ordering::Acquire) {
                GONE => "The client closed the connection before the answer was ready".to_owned(),
                _ => "The request ran past the map's time limit (--map-timeout)".to_owned(),
            },
        ))
    }
}

/// The connections watched: the socket's descriptor and the request it is for.
#[derive(Default)]
struct Watched {
    list: Vec<(u64, i32, Arc<Stop>)>,
    next: u64,
    running: bool,
}

static WATCHED: LazyLock<Mutex<Watched>> = LazyLock::new(Mutex::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Watches the connection `fd` of a running request until the guard is dropped: when its
/// client closes it, `stop` is stopped. The descriptor must stay open as long as the guard
/// lives (the request holds it).
pub(crate) fn watch(fd: Option<i32>, stop: &Arc<Stop>) -> Option<Watch> {
    let fd = fd?;
    let mut watched = lock(&WATCHED);
    let id = watched.next;
    watched.next += 1;
    watched.list.push((id, fd, Arc::clone(stop)));
    if !watched.running {
        watched.running = true;
        let spawned = thread::Builder::new()
            .name("connections".into())
            .spawn(watch_connections);
        if spawned.is_err() {
            watched.running = false;
            watched.list.retain(|(i, _, _)| *i != id);
            return None;
        }
    }
    Some(Watch(id))
}

/// Ends the watch of a connection.
pub(crate) struct Watch(u64);

impl Drop for Watch {
    fn drop(&mut self) {
        lock(&WATCHED).list.retain(|(id, _, _)| *id != self.0);
    }
}

fn watch_connections() {
    loop {
        thread::sleep(WATCH_EVERY);
        let mut watched = lock(&WATCHED);
        if watched.list.is_empty() {
            watched.running = false;
            return;
        }
        for (_, fd, stop) in &watched.list {
            if !stop.stopped() && closed(*fd) {
                stop.gone();
            }
        }
    }
}

/// Whether the client of the socket `fd` closed the connection, or it broke: the socket's TCP
/// state is past the client's end of it. A read is not tried, so bytes the client sent after the
/// request (a pipelined one) are left alone, and the server's own shutdown of its read side
/// (tiny_http's, after a `Connection: close` request) does not count. Other systems, and sockets
/// that are not TCP, only have the time limit.
#[cfg(target_os = "linux")]
fn closed(fd: i32) -> bool {
    // From the kernel's `include/net/tcp_states.h`.
    const TCP_CLOSE: u8 = 7;
    const TCP_CLOSE_WAIT: u8 = 8;
    // SAFETY: `tcp_info` is plain data, for which zeroes are valid.
    let mut info: libc::tcp_info = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::tcp_info>() as libc::socklen_t;
    // SAFETY: `fd` is an open socket of a running request (see `watch`), and `info` is `len`
    // bytes long, as `getsockopt` is told.
    let answer = unsafe {
        libc::getsockopt(
            fd,
            libc::IPPROTO_TCP,
            libc::TCP_INFO,
            (&raw mut info).cast(),
            &mut len,
        )
    };
    answer == 0 && len > 0 && matches!(info.tcpi_state, TCP_CLOSE | TCP_CLOSE_WAIT)
}

#[cfg(not(target_os = "linux"))]
fn closed(_fd: i32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[cfg(target_os = "linux")]
    use std::os::fd::AsRawFd;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_closed_connection_stops_its_request() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let (stop, _) = Stop::new(None);
        let _watch = watch(Some(server.as_raw_fd()), &stop).unwrap();
        // Bytes sent and not read (a pipelined request) do not stop it.
        client.write_all(b"GET / HTTP/1.1\r\n").unwrap();
        thread::sleep(WATCH_EVERY * 3);
        assert!(!stop.stopped());
        assert!(stop.error().is_none());
        drop(client);
        let started = std::time::Instant::now();
        while !stop.stopped() {
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(20));
        }
        assert!(stop.error().unwrap().1.contains("closed the connection"));
        // A child's query stops with it.
        assert!(stop.token().child().is_cancelled());
    }

    #[test]
    fn a_request_stops_after_its_time_limit() {
        let (stop, _deadline) = Stop::new(Some(Duration::from_millis(50)));
        let child = stop.token().child();
        let started = std::time::Instant::now();
        while !child.is_cancelled() {
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(10));
        }
        let error = stop.error().unwrap();
        assert_eq!(error.0, 503);
        assert!(error.1.contains("--map-timeout"), "{}", error.1);
        assert_ne!(error.1, crate::TIMED_OUT);
    }
}
