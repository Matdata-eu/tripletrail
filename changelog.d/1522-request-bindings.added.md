- `$name` request parameters on `/{ds}/sparql`, `/{ds}/query` and `/{ds}/update` give values
  to a query's or an update's variables, each one N-Triples term (an IRI or a literal), as on
  RDF4J and GraphDB: a client passes a user's text without writing it into the query. An
  unused variable, a blank node, a repeated variable or a term that does not parse is a 400
  naming the parameter. `substitutions` (also in the Python `RemoteDataset.query`/`update`,
  `Engine.update` and the rdflib store's update `initBindings`) may now bind any variable of the
  query, not only the selected ones.
