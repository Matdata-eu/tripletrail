- Parsing an RDF body keeps to the request's limits: it stops at the timeout and when the client
  leaves, and the shapes sent to the SHACL service count against the query memory. Each format has a
  deepest nesting, which the [reference](docs/server.md#endpoints) gives; a
  body past it is answered 400.
