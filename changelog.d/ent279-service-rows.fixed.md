- The rows that a built-in service (`pgr`, `path`, `window`, `st`) collects from its sub-selects
  count against the query memory when a limit is set (`--query-memory`, `queryMemory`,
  `query-memory=`). A call whose rows don't fit fails with a 503 that says so. If a routing query
  on a large network is refused now, raise the limit.
