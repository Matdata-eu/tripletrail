- `ORDER BY ?v LIMIT k` no longer reads the best values first when another triple pattern with a
  constant matches only a few triples, such as the offers of one product sorted by price
  (BSBM Q10): those few rows are joined and sorted, 8.4 ms → ~1 ms on a 50M-triple store (#1338).
