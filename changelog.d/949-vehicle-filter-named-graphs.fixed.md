- The vehicle filter of routing never goes unchecked without a word (#949): a `pgr:vehicle` with
  no value for any of the rules (in the default graph, `pgr:data_graph` or the rules graph) was
  routed as if there were no rules, and is now an error that says where the values are read.
  With `--union-default-graph`, `pgr:vehicle`, `pgr:shapes` and the compatibility tables were
  refused as if the caller could read only some graphs; they now validate over every graph.
  See [routing](docs/routing.md#compatibility-shacl).
