- A query with a sub-select under `LATERAL` that uses a variable of the pattern before it without
  selecting it now gets a warning that names the variable: in the `TripleTrail-Warning` header, in
  the log and on the Query page. The answer is the same as before.
