- An alternative property path (`ex:p|ex:q`) gives a row for each of its sides that joins two
  resources, as SPARQL 1.1 and its `UNION` form do. A pair that both sides joined came back once,
  so `COUNT(*)` was too low and `SUM` left values out. The same goes for `!(ex:p|^ex:q)`. Use
  `DISTINCT` where each pair should count once (#2071).
