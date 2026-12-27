- RDF4J clients learn why a dataset refused a write that breaks its shapes (#1661): statements and
  commits answer `409` with the SHACL report in the type of RDF4J's own SHACL store, which its
  Java client raises as a `ValidationException`. A transaction refused at its commit stays open.
  See [RDF4J REST API](docs/server.md#rdf4j-rest-api).
