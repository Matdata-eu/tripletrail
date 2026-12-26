- A query with an `OFFSET` that hits its timeout or its memory limit answers `503`, as without
  `OFFSET`, and an update with one fails. It gave no rows, or too few, and that answer was kept in the
  result cache. An error inside `EXISTS`, `NOT EXISTS` or `MINUS` (such as a limit, or a `SERVICE`
  that fails) now ends the query too.
