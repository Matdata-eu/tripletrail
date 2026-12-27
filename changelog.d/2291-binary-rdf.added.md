- **Binary RDF, RDF4J's own format.** `tripletrail load`, `convert`, `dump` and `query --data` read
  and write `.brf` files, as RDF4J and GraphDB export them; `load` and `convert` read them piece by
  piece, so a large export needs little memory. The server reads and writes
  `application/x-binary-rdf`, and `/repositories/{id}/statements` answers in it, and in TriX,
  RDF/JSON, RDF Thrift and RDF Protobuf (#2291).
