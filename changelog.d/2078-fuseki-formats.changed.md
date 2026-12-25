- Queries answer the formats that Fuseki clients ask for: a text table for `output=text` and
  `Accept: text/plain` (which gave TSV), N-Quads and TriG for a `CONSTRUCT`, and the default format,
  not 406, for an `Accept` that names no format the server writes. An `ASK` as CSV has
  Fuseki's `_askResult` header line.
