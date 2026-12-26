- The functions of `SERVICE <http://w3id.org/tripletrail/st>` stop at the query's timeout and when its
  client leaves, and what they make counts against the query memory (`--query-memory`, `queryMemory`,
  else 1 GiB). Past the limit the query answers 503. See
  [set-returning and window functions](docs/spatial.md#set-returning-and-window-functions).
- `ST_ClusterKMeans` is much faster with many clusters, and so is its `st:max_radius` where it needs
  many more than `st:k`. It may give another number of clusters than before there.
