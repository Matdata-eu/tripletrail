- A spatial join in a sub-select of the `pgr`, `path`, `st` and `window` services no longer loses
  its rows when the sub-select is a `UNION` of edges, or when the service is evaluated while the
  first results of the query are already read (#2524).
