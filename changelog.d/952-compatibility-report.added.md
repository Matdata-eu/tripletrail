- `rail:compatibilityReport` says why routing leaves an edge out (#952): with the same rules
  and edge sub-select as the filter (`pgr:vehicle` with `pgr:rules`, `pgr:shapes`,
  `pgr:constraint`), one row per failing check with the edge, the rule, the path, the edge's and
  the vehicle's values and a message; it stops at the query's `LIMIT`. `pgr:vehicle` can be a
  variable, one report (or route) per vehicle. See
  [routing](docs/routing.md#why-an-edge-is-left-out-railcompatibilityreport).
