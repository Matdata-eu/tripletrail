- `--slow-query-ms` also logs slow map, OGC API, REST, GraphQL and search requests (#885): a
  `slow_request` JSON line on standard error with the request's path, parameters, status and
  time, and its steps: each query it ran inside with its time and hash, and steps such as
  `count facets`, `facet index build` and `draw from index`. The queries' texts are written
  only with `--slow-query-texts`. See [operations](docs/server.md#operations).
