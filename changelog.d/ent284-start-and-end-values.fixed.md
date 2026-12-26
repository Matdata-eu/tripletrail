- The start and end values that `VALUES` or a sub-select gives to `SERVICE
  <http://w3id.org/tripletrail/pgr>` and `SERVICE <http://w3id.org/tripletrail/path>` are kept
  within the query's memory and timeout, and lists of them that have no variable in common are
  no longer combined first. What the path service finds counts against the query memory
  (`--query-memory`, `queryMemory`, else 1 GiB); past it the query answers 503.
