- A triple term nested more than 128 levels deep (`<<( s p <<( … )>> )>>`) is a syntax error in
  N-Triples, N-Quads, Turtle, TriG and RDF/XML uploads, `tripletrail load`, the Python `parse`
  and `Engine.load`, and in the JSON and XML answers of `SERVICE` endpoints, the same limit as
  Oxigraph's. Much deeper terms could overflow the stack. oxttl is vendored for this until a
  release has the limit. See [the Graph Store endpoint](docs/server.md#endpoints).
