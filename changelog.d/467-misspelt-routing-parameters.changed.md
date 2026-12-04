- A misspelt routing parameter names itself as unknown, with the nearest parameter (#467):
  `pgr:start_vd ex:a` answered 400 `unexpected IRI for pgr:start_vd`, which read as if the
  vertex were wrong; it now says `unknown parameter pgr:start_vd; did you mean
  pgr:start_vid?`. A misspelt result column names the nearest column too. See
  [routing](docs/routing.md).
