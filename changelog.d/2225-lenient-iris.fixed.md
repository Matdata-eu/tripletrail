- A store on disk opens again after a lenient load (`lenient=True` in Python) of IRIs that are not
  valid, such as one with a space, and after an update that uses them. It ended with "corrupt store
  file", and the commits after it could not be reached. Stores in that state open now, except
  where an IRI holds a line break or `<`. An error about a damaged log names the line, and [the
  documentation](docs/server.md#upgrading-tripletrail) says how to correct it (#2225).
