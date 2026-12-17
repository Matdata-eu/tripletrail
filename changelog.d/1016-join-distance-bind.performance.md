- A distance join written with a `BIND` of the distance (`BIND(geof:distance(?wa, ?wb, uom:metre)
  AS ?d) FILTER(?d < 30)`) now returns the distances the join measured instead of computing each
  row's distance again: about 3x faster on 40,000 points, about as fast as the inline `FILTER`
  (#1016).
