# tiny_http, patched for TripleTrail

Base: tiny_http 0.12.0

This is [tiny_http](https://crates.io/crates/tiny_http) 0.12.0 (MIT OR Apache-2.0, by
Pierre Krieger, Corey Farwell and contributors; used here under the MIT license, see
`LICENSE-MIT`), used through `[patch.crates-io]` in the workspace. Every change is marked with
a `tripletrail (#…)` comment.

Issue #549: when a response's body fails to read half way (a streamed
SPARQL result whose query fails or times out after the headers were sent), tiny_http still
ended a chunked body with its last, empty chunk and kept the connection open. A client then
took the cut body for a whole one, and a pooled client could read the next response on that
connection out of step. Now:

- `src/response.rs`: the chunked encoder writes through a gate that is shut once the body
  has failed, so the last chunk it writes when dropped goes nowhere (nothing is leaked).
- `src/request.rs`, `src/client.rs`, `src/util/refined_tcp_stream.rs`: a response that failed
  half way shuts the connection down both ways, so the client sees a cut response and sends
  no further request on it.

Issue #690: `src/util/task_pool.rs`, `TaskPool::spawn` added a thread only when no thread was
waiting. Threads woken for queued connections still count as waiting until they take the
queue's lock, which `spawn` holds, so a burst of keep-alive connections was queued behind the
first four, each served until it closed (with a pooled client, never). Now a thread is added
unless more threads wait than tasks are queued. Upstream has the same code.

Issue #878: a slow request whose client left kept its worker thread busy, and a stopped server
kept its port until its accept thread next woke. Now:

- `src/connection.rs`, `src/util/refined_tcp_stream.rs`, `src/client.rs`, `src/request.rs`:
  `Request::socket_fd` gives the socket of a request (unix), so the server can notice that its
  client closed the connection while the request still runs.
- `src/lib.rs`: `Server::close_listener` wakes the accept thread, which drops the listening
  socket at once, so the port is free when the server returns from `shutdown`.

Issue #1035: the accept thread unwrapped `try_clone` on each new connection and left its loop
on any `accept` error, so running out of file descriptors stopped it for good. Now:

- `src/util/refined_tcp_stream.rs`, `src/client.rs`: taking the extra handles on a connection
  returns its error (`Stream::try_clone`, `RefinedTcpStream::new`, `closer`,
  `ClientConnection::new`).
- `src/lib.rs`, `src/util/accept_errors.rs`: a connection that fails to start, or a failed
  `accept`, is dropped and the loop goes on, after a pause of 5 ms doubling to 500 ms while
  the errors last; the dropped connections are reported on stderr at most once a minute. The
  loop still ends when the server closes.
- `src/util/task_pool.rs`: threads start with `thread::Builder`, so a thread that cannot be
  started (a process or memory limit) is an error that drops its connection, not a panic on
  the accept thread with the pool's lock held; `pool_survives_a_failed_thread` tests it.

Issue #1037: each open connection held a thread for as long as the client kept it, with the
default stack. Now:

- `src/lib.rs`, `src/connection.rs`: `Server::from_listener_with_idle` sets a read timeout on
  each accepted socket, so a connection that sends nothing for that long ends its read loop
  and gives its thread back (an answer still being written finishes first); `from_listener`
  keeps no timeout.
- `src/lib.rs`: a connection's thread has a 256 KiB stack, as it only reads requests.

Issue #1051: a connection's thread took about 490 KB, as the server's allocator gave its first
allocations their own pages in transparent huge pages. Now:

- `src/lib.rs`, `src/util/task_pool.rs`: `on_connection_thread_start(f)` names a function that
  each thread reading connections runs first (`TaskPool::with_thread_setup`); the server uses
  it to give those threads an allocator pool of their own.

Issues ent#251, ent#257 and ent#259: requests that wait for a worker held up the ones that
must be answered at once. Now:

- `src/lib.rs`: `Server::set_front(f)` shows each request to `f` before it is queued, so the
  server can answer some of them on threads of their own.
- `src/client.rs`, `src/util/sequential.rs`: a connection's next request is handed on once the
  answer before it is written (`SequentialWriter::wait_turn`), so pipelined requests take one
  thread at a time.
- `src/request.rs`, `src/client.rs`: a request that offers to upgrade the connection is read as
  any other, by its `Content-Length` or its chunks, and the connection stays open after it.
  `Request::upgrade` is gone: the server upgrades no connection.

Issue ent#280: the rest of a body that the server did not read is dropped in small pieces:

- `src/util/equal_reader.rs`: through a buffer of 8 KiB.

Issue ent#275: a client that was slow within a request had no time limit. Now:

- `src/util/paced.rs`, `src/client.rs`, `src/request.rs`: a body that brings too little over the
  idle time of `Server::from_listener_with_idle` fails with `TimedOut`, and no further request is
  read from its connection.
- `src/util/equal_reader.rs`: the rest of an unread body is waited for 30 seconds at most.
- `src/lib.rs`, `src/connection.rs`: the idle time is also the write timeout of the socket.
- `src/client.rs`: a request line and its headers have at most 1 MiB, else a 431.
- `src/lib.rs`, `src/util/refined_tcp_stream.rs`: `on_client_wait(f)` names a function told when
  a thread starts and stops waiting for a client.

Issue ent#282: a body in chunks is read by a reader of our own, not the `chunked_transfer` crate,
which writes the answers still:

- `src/util/chunked.rs`, `src/request.rs`: what is not data has a limit, an invalid or cut body is an
  error that ends the connection, and the rest of an unread body is dropped, as that of one with a
  length is.

Issue ent#305: a body of unknown length was read whole to learn its length when the client asked
for no chunks:

- `src/response.rs`: a client of HTTP/1.1 gets such a body in chunks, whatever its `TE` header says.
  For HTTP/1.0 the server gives the length itself (`with_length` in `tripletrail-server`).

Issue ent#281:

- `src/lib.rs`, `src/util/equal_reader.rs`, `src/util/chunked.rs`: `on_unread_body(f)` names a
  function told when a thread starts and stops dropping the rest of an unread body.
