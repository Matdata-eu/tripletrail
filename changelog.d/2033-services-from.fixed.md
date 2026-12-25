- The `pgr`, `path`, `st` and `window` services read the graphs that the query names with `FROM`,
  `default-graph-uri`, `USING` or `WITH` (in Python `default_graph`). Before, they
  read the store's default graph, so that a route `FROM` the planned network was computed on
  another one (#2033).
