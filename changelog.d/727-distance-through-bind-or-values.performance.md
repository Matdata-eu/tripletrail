- Distance joins and selections written with `BIND` or `VALUES` use the spatial index (#727):
  `BIND(geof:distance(?a, ?b, uom:metre) AS ?d) FILTER(?d < 30)`, and a bound, unit or point
  from a `BIND` of a constant or a one-row `VALUES` block. On 40,000 points they ran past a 15 s
  timeout; now they take the time of the inline `FILTER`. See
  [the spatial index](docs/spatial-index.md#how-it-works).
