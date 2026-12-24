- A query `FROM` one graph, or with one `default-graph-uri`, is as fast as the same query with
  `GRAPH <graph>`: it uses the same indexes and shortcuts (#1707). It was 5 to 10 times slower.
