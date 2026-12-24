- Search by any area (#1645): `area` in the model of `/{ds}/search/results`, `/search/values` and
  `/search/sparql` also takes a geometry (WKT, or the IRI of a resource that has one) with the
  relations and the distance of the map, such as
  `{"geometry": "POLYGON((…))", "rel": "within"}`. A box still works as before.
  `/search/values` now also takes its parameters as a form, for a long area. See
  [the search builder](docs/server.md#the-search-builder).
