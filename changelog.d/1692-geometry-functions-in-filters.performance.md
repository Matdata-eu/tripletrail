- `geof:dimension`, `geof:geometryType`, `geof:isEmpty`, `geof:metricLength` and
  `geof:metricArea` of a variable are fast in a `FILTER` or a `BIND`: they read the store's parsed
  geometries on every core, and not row by row. On a million resources a count of the lines takes
  0.13 s instead of 4.3 s, and the Search page lists the resources of a geometry type or a length
  in 0.8 s instead of 9 to 13 s. `MIN`, `MAX` and `isNumeric` of a number that a `BIND` computed
  are on this path too
  ([#1692](https://github.com/Matdata-eu/tripletrail/issues/1692)).
