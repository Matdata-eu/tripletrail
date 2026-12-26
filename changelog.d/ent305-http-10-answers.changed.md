- A client of HTTP/1.0 gets an answer of 64 MiB at most, and a 503 that names HTTP/1.1 for a larger
  one. An answer that the timeout stops is a 503 for such a client, where the connection closed
  without one. Behind nginx, set `proxy_http_version 1.1`.
