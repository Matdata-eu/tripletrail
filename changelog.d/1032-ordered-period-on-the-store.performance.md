- `tt:hasPeriod` after a `VALUES` block or another pattern that binds its subject reads only
  those subjects' periods, and `tts:orderedPeriod` reads the periods of its focus nodes through
  the query engine when the data graph is the store's default graph (#1032). One focus node of
  a 200,000-interval store validates in about 40 ms instead of 22 s; 1.5 million intervals
  validate in 30 s instead of 4 min 50 s. See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
