- A `LIMIT` or `OFFSET` in a SPARQL-based SHACL constraint, a SPARQL validator or a SHACL-AF rule
  counts the rows of each focus node. It counted those of up to 4,096 focus nodes together, so
  validation missed violations, rules inferred too little, and an `ASK` validator with a limit
  reported values that conform (#1860).
