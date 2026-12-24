- `infer=false` on the RDF4J endpoints (queries and `statements`) leaves out the inferred
  triples of a dataset that keeps its entailment (`--rdfs`, `--owl-rl`), so an export of the
  asserted data holds only that. It was ignored. GraphDB's `FROM <http://www.ontotext.com/explicit>`
  and `…/implicit` work there too (#1772).
