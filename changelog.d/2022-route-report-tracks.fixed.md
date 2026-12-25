- `tt:compatibilityReport` with a start and an end checks every row of an edge, such as every track of
  a section, not only the first (#2022). It said that a section conforms when its first track did,
  while `tt:route` left the section out. `tt:conforms` is also `false` in the report without a route on the rows of a
  track that is only unknown, when another track of the edge fails. See
  [Routing](docs/routing.md#why-an-edge-is-left-out-ttcompatibilityreport).
