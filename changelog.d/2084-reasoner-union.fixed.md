- `tripletrail config import-fuseki` writes `union-default-graph: true` for a dataset with a reasoner.
  Without it, queries on the moved dataset did not read the inferred triples.
