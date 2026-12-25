- What a routing function finds counts against the query memory (`--query-memory`, `queryMemory`,
  else 1 GiB), and every function stops at the query's timeout (enterprise#253, enterprise#254). Past
  the limit the query answers 503. See [Routing](docs/routing.md#graph-analysis).
