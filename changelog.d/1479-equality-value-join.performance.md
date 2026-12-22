- `FILTER(?a = ?b)` between parts of a pattern that share no variable is a join on the
  values, not a cross product, for literals too (strings, numbers of any type, dates in any
  time zone), after a `BIND`, between sub-selects, and for an `||` of such equalities: a
  join of 300,000 rows with 20,000 that timed out at 20 s takes about 70 ms, and its `||` form
  0.23 s (#1479). `#pragma tt.equality-rewrite off` evaluates the filter as written.
