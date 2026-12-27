- The Import page's endpoint (`POST /{ds}/import`) reads a long CSV file faster and in much less
  memory. The reading ends at `--timeout` and when the client leaves, and keeps to
  `--query-memory`. Two files are read at once; another one gets a 503 with `Retry-After`.
