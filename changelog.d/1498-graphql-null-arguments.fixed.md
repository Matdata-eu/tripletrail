- GraphQL reads a `null` argument, written so or from a variable the request leaves out, as no
  argument, and a `null` key in `filter` as no filter (#1498). These failed with "not a string":
  the first page of a Relay-style query with `$after` (`stations(after: $after)` with no `after`
  variable) answers its records now.
