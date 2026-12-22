- A spatial test against a large constant box (a map filtered by country, say) no longer holds
  several times `--query-memory` outside the limit: when the index's candidates, put in the
  query as a `VALUES` block of their literals, would pass the query's memory, the test is left
  to the `FILTER` instead, with the same answer. `/explain` counts these as
  `values_over_memory`. Eight concurrent such queries at `64M` took 1.8 GB above idle memory
  before and 260 MB now (#1551).
