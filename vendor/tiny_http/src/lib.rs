//! # Simple usage
//!
//! ## Creating the server
//!
//! The easiest way to create a server is to call `Server::http()`.
//!
//! The `http()` function returns an `IoResult<Server>` which will return an error
//! in the case where the server creation fails (for example if the listening port is already
//! occupied).
//!
//! ```no_run
//! let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
//! ```
//!
//! A newly-created `Server` will immediately start listening for incoming connections and HTTP
//! requests.
//!
//! ## Receiving requests
//!
//! Calling `server.recv()` will block until the next request is available.
//! This function returns an `IoResult<Request>`, so you need to handle the possible errors.
//!
//! ```no_run
//! # let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
//!
//! loop {
//!     // blocks until the next request is received
//!     let request = match server.recv() {
//!         Ok(rq) => rq,
//!         Err(e) => { println!("error: {}", e); break }
//!     };
//!
//!     // do something with the request
//!     // ...
//! }
//! ```
//!
//! In a real-case scenario, you will probably want to spawn multiple worker tasks and call
//! `server.recv()` on all of them. Like this:
//!
//! ```no_run
//! # use std::sync::Arc;
//! # use std::thread;
//! # let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
//! let server = Arc::new(server);
//! let mut guards = Vec::with_capacity(4);
//!
//! for _ in (0 .. 4) {
//!     let server = server.clone();
//!
//!     let guard = thread::spawn(move || {
//!         loop {
//!             let rq = server.recv().unwrap();
//!
//!             // ...
//!         }
//!     });
//!
//!     guards.push(guard);
//! }
//! ```
//!
//! If you don't want to block, you can call `server.try_recv()` instead.
//!
//! ## Handling requests
//!
//! The `Request` object returned by `server.recv()` contains informations about the client's request.
//! The most useful methods are probably `request.method()` and `request.url()` which return
//! the requested method (`GET`, `POST`, etc.) and url.
//!
//! To handle a request, you need to create a `Response` object. See the docs of this object for
//! more infos. Here is an example of creating a `Response` from a file:
//!
//! ```no_run
//! # use std::fs::File;
//! # use std::path::Path;
//! let response = tiny_http::Response::from_file(File::open(&Path::new("image.png")).unwrap());
//! ```
//!
//! All that remains to do is call `request.respond()`:
//!
//! ```no_run
//! # use std::fs::File;
//! # use std::path::Path;
//! # let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
//! # let request = server.recv().unwrap();
//! # let response = tiny_http::Response::from_file(File::open(&Path::new("image.png")).unwrap());
//! let _ = request.respond(response);
//! ```
#![forbid(unsafe_code)]
#![deny(rust_2018_idioms)]
#![allow(clippy::match_like_matches_macro)]
#![allow(dead_code, unused_imports)] // tripletrail: warnings tiny_http 0.12 has as published

#[cfg(any(feature = "ssl-openssl", feature = "ssl-rustls"))]
use zeroize::Zeroizing;

use std::error::Error;
use std::io::Error as IoError;
use std::io::ErrorKind as IoErrorKind;
use std::io::Result as IoResult;
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use client::ClientConnection;
use connection::Connection;
use util::MessagesQueue;

pub use common::{HTTPVersion, Header, HeaderField, Method, StatusCode};
pub use connection::{ConfigListenAddr, ListenAddr, Listener};
pub use request::{ReadWrite, Request};
pub use response::{Response, ResponseBox};
pub use test::TestRequest;
/// tripletrail (#1035): for the server's tests.
#[doc(hidden)]
pub use util::pool_survives_a_failed_thread;

mod client;
mod common;
mod connection;
mod request;
mod response;
mod ssl;
mod test;
mod util;

/// tripletrail (#1037): the stack of a connection's thread.
const CONNECTION_STACK: usize = 256 << 10;

/// tripletrail (#1051): what each thread that serves connections runs first.
static CONNECTION_THREAD_START: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// tripletrail (#1051): `f` runs first on each thread that reads connections, of every server
/// created after this call (such as to give those threads an allocator of their own).
/// Only the first call counts; it returns whether it was this one.
pub fn on_connection_thread_start(f: fn()) -> bool {
    CONNECTION_THREAD_START.set(f).is_ok()
}

/// tripletrail (ent#275): told when a thread starts and stops waiting for a client.
static CLIENT_WAIT: std::sync::OnceLock<fn(bool)> = std::sync::OnceLock::new();

/// tripletrail (ent#275): `f(true)` runs on a thread before each read from and write to a
/// connection, and `f(false)` after it, so that the server knows which of its threads wait for
/// their client. Only the first call counts.
pub fn on_client_wait(f: fn(bool)) {
    CLIENT_WAIT.set(f).ok();
}

/// tripletrail (ent#275): a read or write, for [`on_client_wait`].
pub(crate) struct ClientWait(Option<fn(bool)>);

impl ClientWait {
    pub(crate) fn start() -> Self {
        let told = CLIENT_WAIT.get().copied();
        if let Some(f) = told {
            f(true);
        }
        Self(told)
    }
}

impl Drop for ClientWait {
    fn drop(&mut self) {
        if let Some(f) = self.0 {
            f(false);
        }
    }
}

/// tripletrail (ent#281): told when a thread starts and stops dropping an unread body.
static UNREAD_BODY: std::sync::OnceLock<fn(bool)> = std::sync::OnceLock::new();

/// tripletrail (ent#281): `f(true)` runs on a thread before it reads and drops the rest of a
/// body, which may wait for its client, and `f(false)` after it. Only the first call counts.
pub fn on_unread_body(f: fn(bool)) {
    UNREAD_BODY.set(f).ok();
}

/// tripletrail (ent#281): the dropping of an unread body, for [`on_unread_body`].
pub(crate) struct UnreadBody(Option<fn(bool)>);

impl UnreadBody {
    pub(crate) fn start() -> Self {
        let told = UNREAD_BODY.get().copied();
        if let Some(f) = told {
            f(true);
        }
        Self(told)
    }
}

impl Drop for UnreadBody {
    fn drop(&mut self) {
        if let Some(f) = self.0 {
            f(false);
        }
    }
}

/// The main class of this library.
///
/// Destroying this object will immediately close the listening socket and the reading
///  part of all the client's connections. Requests that have already been returned by
///  the `recv()` function will not close and the responses will be transferred to the client.
pub struct Server {
    // should be false as long as the server exists
    // when set to true, all the subtasks will close within a few hundreds ms
    close: Arc<AtomicBool>,

    // queue for messages received by child threads
    messages: Arc<MessagesQueue<Message>>,

    // tripletrail (ent#251): what sees each request before the queue
    front: Arc<OnceLock<Front>>,

    // result of TcpListener::local_addr()
    listening_addr: ListenAddr,
}

/// tripletrail (ent#251): takes a request out of the queue's way, or gives it back.
type Front = Box<dyn Fn(Request) -> Option<Request> + Send + Sync>;

enum Message {
    Error(IoError),
    NewRequest(Request),
}

impl From<IoError> for Message {
    fn from(e: IoError) -> Message {
        Message::Error(e)
    }
}

impl From<Request> for Message {
    fn from(rq: Request) -> Message {
        Message::NewRequest(rq)
    }
}

// this trait is to make sure that Server implements Share and Send
#[doc(hidden)]
trait MustBeShareDummy: Sync + Send {}
#[doc(hidden)]
impl MustBeShareDummy for Server {}

pub struct IncomingRequests<'a> {
    server: &'a Server,
}

/// Represents the parameters required to create a server.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// The addresses to try to listen to.
    pub addr: ConfigListenAddr,

    /// If `Some`, then the server will use SSL to encode the communications.
    pub ssl: Option<SslConfig>,
}

/// Configuration of the server for SSL.
#[derive(Debug, Clone)]
pub struct SslConfig {
    /// Contains the public certificate to send to clients.
    pub certificate: Vec<u8>,
    /// Contains the ultra-secret private key used to decode communications.
    pub private_key: Vec<u8>,
}

impl Server {
    /// Shortcut for a simple server on a specific address.
    #[inline]
    pub fn http<A>(addr: A) -> Result<Server, Box<dyn Error + Send + Sync + 'static>>
    where
        A: ToSocketAddrs,
    {
        Server::new(ServerConfig {
            addr: ConfigListenAddr::from_socket_addrs(addr)?,
            ssl: None,
        })
    }

    /// Shortcut for an HTTPS server on a specific address.
    #[cfg(any(feature = "ssl-openssl", feature = "ssl-rustls"))]
    #[inline]
    pub fn https<A>(
        addr: A,
        config: SslConfig,
    ) -> Result<Server, Box<dyn Error + Send + Sync + 'static>>
    where
        A: ToSocketAddrs,
    {
        Server::new(ServerConfig {
            addr: ConfigListenAddr::from_socket_addrs(addr)?,
            ssl: Some(config),
        })
    }

    #[cfg(unix)]
    #[inline]
    /// Shortcut for a UNIX socket server at a specific path
    pub fn http_unix(
        path: &std::path::Path,
    ) -> Result<Server, Box<dyn Error + Send + Sync + 'static>> {
        Server::new(ServerConfig {
            addr: ConfigListenAddr::unix_from_path(path),
            ssl: None,
        })
    }

    /// Builds a new server that listens on the specified address.
    pub fn new(config: ServerConfig) -> Result<Server, Box<dyn Error + Send + Sync + 'static>> {
        let listener = config.addr.bind()?;
        Self::from_listener(listener, config.ssl)
    }

    /// Builds a new server using the specified TCP listener.
    ///
    /// This is useful if you've constructed TcpListener using some less usual method
    /// such as from systemd. For other cases, you probably want the `new()` function.
    pub fn from_listener<L: Into<Listener>>(
        listener: L,
        ssl_config: Option<SslConfig>,
    ) -> Result<Server, Box<dyn Error + Send + Sync + 'static>> {
        Self::from_listener_with_idle(listener, ssl_config, None)
    }

    /// tripletrail (#1037): as [`Server::from_listener`], and a connection that sends nothing
    /// for `idle` (between requests, or within one) is closed, so that it gives back its thread.
    pub fn from_listener_with_idle<L: Into<Listener>>(
        listener: L,
        ssl_config: Option<SslConfig>,
        idle: Option<std::time::Duration>,
    ) -> Result<Server, Box<dyn Error + Send + Sync + 'static>> {
        let listener = listener.into();
        // building the "close" variable
        let close_trigger = Arc::new(AtomicBool::new(false));

        // building the TcpListener
        let (server, local_addr) = {
            let local_addr = listener.local_addr()?;
            log::debug!("Server listening on {}", local_addr);
            (listener, local_addr)
        };

        // building the SSL capabilities
        #[cfg(all(feature = "ssl-openssl", feature = "ssl-rustls"))]
        compile_error!(
            "Features 'ssl-openssl' and 'ssl-rustls' must not be enabled at the same time"
        );
        #[cfg(not(any(feature = "ssl-openssl", feature = "ssl-rustls")))]
        type SslContext = ();
        #[cfg(any(feature = "ssl-openssl", feature = "ssl-rustls"))]
        type SslContext = crate::ssl::SslContextImpl;
        let ssl: Option<SslContext> = {
            match ssl_config {
                #[cfg(any(feature = "ssl-openssl", feature = "ssl-rustls"))]
                Some(config) => Some(SslContext::from_pem(
                    config.certificate,
                    Zeroizing::new(config.private_key),
                )?),
                #[cfg(not(any(feature = "ssl-openssl", feature = "ssl-rustls")))]
                Some(_) => return Err(
                    "Building a server with SSL requires enabling the `ssl` feature in tiny-http"
                        .into(),
                ),
                None => None,
            }
        };

        // creating a task where server.accept() is continuously called
        // and ClientConnection objects are pushed in the messages queue
        let messages = MessagesQueue::with_capacity(8);

        let inside_close_trigger = close_trigger.clone();
        let inside_messages = messages.clone();
        let front = Arc::new(OnceLock::<Front>::new());
        let inside_front = front.clone();
        thread::spawn(move || {
            // a tasks pool is used to dispatch the connections into threads
            // tripletrail (#1037): a connection's thread only reads its requests (the server's
            // workers answer them), so a small stack is enough; the default is the address
            // space a query may need.
            let tasks_pool = util::TaskPool::with_thread_setup(
                Some(CONNECTION_STACK),
                CONNECTION_THREAD_START.get().copied(),
            );

            log::debug!("Running accept thread");
            // tripletrail (#1035): an error on one connection, or a failed accept (such as no
            // file descriptor left), drops that connection and the loop goes on, after a pause
            // that grows while the errors last; it is reported at most once a minute.
            let mut errors = util::AcceptErrors::default();
            while !inside_close_trigger.load(Relaxed) {
                let new_client = match server.accept() {
                    Ok((sock, _)) => {
                        use util::RefinedTcpStream;
                        if idle.is_some() {
                            sock.set_read_timeout(idle).ok();
                            sock.set_write_timeout(idle).ok();
                        }
                        let pair = match ssl {
                            None => RefinedTcpStream::new(sock),
                            #[cfg(any(feature = "ssl-openssl", feature = "ssl-rustls"))]
                            Some(ref ssl) => {
                                // trying to apply SSL over the connection
                                // if an error occurs, we just close the socket and resume listening
                                let sock = match ssl.accept(sock) {
                                    Ok(s) => s,
                                    Err(_) => continue,
                                };

                                RefinedTcpStream::new(sock)
                            }
                            #[cfg(not(any(feature = "ssl-openssl", feature = "ssl-rustls")))]
                            Some(ref _ssl) => unreachable!(),
                        };

                        match pair.and_then(|(r, w)| ClientConnection::new(w, r, idle)) {
                            Ok(client) => {
                                errors.ok();
                                Ok(client)
                            }
                            Err(e) => {
                                errors.failed(&e);
                                continue;
                            }
                        }
                    }
                    Err(e) => Err(e),
                };

                match new_client {
                    Ok(client) => {
                        let messages = inside_messages.clone();
                        let front = inside_front.clone();
                        let mut client = Some(client);
                        let started = tasks_pool.spawn(Box::new(move || {
                            if let Some(client) = client.take() {
                                // Synchronization is needed for HTTPS requests to avoid a deadlock
                                if client.secure() {
                                    let (sender, receiver) = mpsc::channel();
                                    for rq in client {
                                        messages.push(rq.with_notify_sender(sender.clone()).into());
                                        receiver.recv().unwrap();
                                    }
                                } else {
                                    for rq in client {
                                        let rq = match front.get() {
                                            Some(front) => front(rq),
                                            None => Some(rq),
                                        };
                                        if let Some(rq) = rq {
                                            messages.push(rq.into());
                                        }
                                    }
                                }
                            }
                        }));
                        // tripletrail (#1035): no thread for it (a process or memory limit):
                        // the connection is dropped, and the loop goes on.
                        if let Err(e) = started {
                            errors.failed(&e);
                        }
                    }

                    Err(e) => {
                        log::error!("Error accepting new client: {}", e);
                        if inside_close_trigger.load(Relaxed) {
                            break;
                        }
                        errors.failed(&e);
                    }
                }
            }
            log::debug!("Terminating accept thread");
            // tripletrail (#878): the port is free once the loop ends, whatever the
            // connections still being answered.
            drop(server);
        });

        // result
        Ok(Server {
            messages,
            front,
            close: close_trigger,
            listening_addr: local_addr,
        })
    }

    /// Returns an iterator for all the incoming requests.
    ///
    /// The iterator will return `None` if the server socket is shutdown.
    #[inline]
    pub fn incoming_requests(&self) -> IncomingRequests<'_> {
        IncomingRequests { server: self }
    }

    /// Returns the address the server is listening to.
    #[inline]
    pub fn server_addr(&self) -> ListenAddr {
        self.listening_addr.clone()
    }

    /// Returns the number of clients currently connected to the server.
    pub fn num_connections(&self) -> usize {
        unimplemented!()
        //self.requests_receiver.lock().len()
    }

    /// Blocks until an HTTP request has been submitted and returns it.
    pub fn recv(&self) -> IoResult<Request> {
        match self.messages.pop() {
            Some(Message::Error(err)) => Err(err),
            Some(Message::NewRequest(rq)) => Ok(rq),
            None => Err(IoError::new(IoErrorKind::Other, "thread unblocked")),
        }
    }

    /// Same as `recv()` but doesn't block longer than timeout
    pub fn recv_timeout(&self, timeout: Duration) -> IoResult<Option<Request>> {
        match self.messages.pop_timeout(timeout) {
            Some(Message::Error(err)) => Err(err),
            Some(Message::NewRequest(rq)) => Ok(Some(rq)),
            None => Ok(None),
        }
    }

    /// Same as `recv()` but doesn't block.
    pub fn try_recv(&self) -> IoResult<Option<Request>> {
        match self.messages.try_pop() {
            Some(Message::Error(err)) => Err(err),
            Some(Message::NewRequest(rq)) => Ok(Some(rq)),
            None => Ok(None),
        }
    }

    /// tripletrail (ent#251): `front` sees each request before it is queued for `recv`, on the
    /// thread that reads its connection, and must return at once: it keeps the request, to have
    /// it answered elsewhere, or gives it back for the queue. Only the first one set counts.
    /// (Connections with this crate's own TLS, which the server does not use, go by it.)
    pub fn set_front(&self, front: impl Fn(Request) -> Option<Request> + Send + Sync + 'static) {
        let _ = self.front.set(Box::new(front));
    }

    /// tripletrail (#878): stops accepting connections and closes the listening socket, so
    /// that another server can listen on the address at once; the connections open go on
    /// being answered (`recv` still gives their requests).
    pub fn close_listener(&self) {
        if self.close.swap(true, Relaxed) {
            return;
        }
        // Connect briefly to ourselves to unblock the accept thread, as `drop` does.
        let maybe_stream = match &self.listening_addr {
            ListenAddr::IP(addr) => TcpStream::connect(addr).map(Connection::from),
            #[cfg(unix)]
            ListenAddr::Unix(addr) => match addr.as_pathname() {
                Some(path) => std::os::unix::net::UnixStream::connect(path).map(Connection::from),
                None => return,
            },
        };
        if let Ok(stream) = maybe_stream {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Unblock thread stuck in recv() or incoming_requests().
    /// If there are several such threads, only one is unblocked.
    /// This method allows graceful shutdown of server.
    pub fn unblock(&self) {
        self.messages.unblock();
    }
}

impl Iterator for IncomingRequests<'_> {
    type Item = Request;
    fn next(&mut self) -> Option<Request> {
        self.server.recv().ok()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.close.store(true, Relaxed);
        // Connect briefly to ourselves to unblock the accept thread
        let maybe_stream = match &self.listening_addr {
            ListenAddr::IP(addr) => TcpStream::connect(addr).map(Connection::from),
            #[cfg(unix)]
            ListenAddr::Unix(addr) => {
                // TODO: use connect_addr when its stabilized.
                let path = addr.as_pathname().unwrap();
                std::os::unix::net::UnixStream::connect(path).map(Connection::from)
            }
        };
        if let Ok(stream) = maybe_stream {
            let _ = stream.shutdown(Shutdown::Both);
        }

        #[cfg(unix)]
        if let ListenAddr::Unix(addr) = &self.listening_addr {
            if let Some(path) = addr.as_pathname() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}
