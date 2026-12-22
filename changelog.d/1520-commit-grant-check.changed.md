- The store checks each commit of a request against the caller's graph grants
  (`sg:writeGraph`, `sg:appendAllGraphs`, `sg:appendGraph`), after the route's own check: a
  write past them is refused whole with 403 and nothing written. Writers of the whole dataset
  are not checked (#1520).
