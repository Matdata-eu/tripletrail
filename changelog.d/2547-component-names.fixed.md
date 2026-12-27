- `pgr_connectedComponents` and `pgr_strongComponents` name a component of numbered vertices by its
  smallest number, as pgRouting does: one with 3 and 10 is 3. It was 10, the first as text. The
  rows of these functions, `pgr_floydWarshall` and `pgr_johnson` come in that order too. IRIs are
  compared by their text, as before (#2547).
