- The query memory (`--query-memory`) covers more of what a request keeps: the values of
  TripleTrail's own aggregates, the rows of a GeoParquet result, a `CONSTRUCT` as RDF/JSON, and
  the results of SPARQL constraints and the triples of rules in SHACL. Past it, the request
  answers 503. A `DELETE … INSERT … WHERE` of many rows takes less memory, and so do
  `st:ST_Extent`, `st:ST_3DExtent` and `geof:aggBoundingBox`.
