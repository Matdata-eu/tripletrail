- SPARQL-based SHACL constraints (`sh:sparql`) run on the query engine, so a constraint takes about
  as long as the same query on its own. One that joins two hops of a 50,000-node network validates
  in 0.2 s instead of 1.1 s or more, in the default graph and in a named one (#1706). See
  [validation](docs/validation-and-reasoning.md) for when the slower evaluator still runs.
