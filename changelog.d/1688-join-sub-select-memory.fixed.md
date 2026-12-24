- A GeoSPARQL join of two classes with a sub-select on one side keeps to `--query-memory` (#1688).
  Each pair was held with the text of its terms, several times over: 13 million pairs took 9 GB
  with a limit of 1 GB. They are now held as numbers, and the query is faster. A join that cannot
  be made that way, such as one with a `UNION` on a side, fails with 503 at the limit.
