- An operation on very large geometries (a relation, an overlay, a buffer) keeps to the query's
  timeout and memory limit: one that would take more is refused before it starts, with the same
  error as other queries past `--query-memory`.
