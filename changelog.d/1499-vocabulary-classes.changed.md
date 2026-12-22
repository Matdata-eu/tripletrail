- SHACL shapes and OWL or RDFS ontologies loaded as data are no longer records (#1499). SHACL's
  own classes (`sh:NodeShape`, `sh:PropertyShape`…) get no generated shape, and the classes of
  OWL, RDF and RDFS (`owl:Class`, `owl:ObjectProperty`, `owl:NamedIndividual`, `rdfs:Class`,
  `rdf:Property`…) are shown by Search and the describe pages only. **API change:** they leave
  the map, the OGC API collections, the REST API's datasets, the GraphQL schema, the Records
  page and the AI assistant's classes. Their triples stay data for SPARQL.
