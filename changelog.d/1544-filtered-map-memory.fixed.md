- A map filtered by facet values (a country, an infrastructure manager) and panned no longer
  takes the server's memory: those filters, with a box, are tested in the facet index instead
  of a query per facet that tested the box on every feature again, and the queries of map and
  OGC API requests take turns, at most one per core at once in the whole server. On RINF,
  five such requests at once went from over 11 GB (killed) to about 110 MB, and one from a
  60 s timeout to 0.4 s (#1544).
