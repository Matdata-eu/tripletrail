- A query in which an `st:` function gets geometries in two coordinate systems says so: the
  answer has a `TripleTrail-Warning` header that names the two systems, the server's log has the
  same line, and the Query page shows it above the results. Until now the rows were left out
  without a word ([#1763](https://github.com/Matdata-eu/tripletrail/issues/1763)).
