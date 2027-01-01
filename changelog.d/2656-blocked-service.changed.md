- A `SERVICE` call that the server may not make says which rule blocked it: the endpoint is not on the
  list of `--service-allow`, or the caller's access is limited to some graphs or rows. With `SERVICE
  SILENT` the `TripleTrail-Warning` header says it, which the Query page shows.
