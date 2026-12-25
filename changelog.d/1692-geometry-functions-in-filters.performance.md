- `geof:dimension`, `geof:geometryType`, `geof:isEmpty`, `geof:metricLength` and
  `geof:metricArea` of a variable are fast in a `FILTER` or a `BIND`: they read the store's parsed
  geometries on every core, and not row by row. On a million resources a count of the lines takes
  0.10 s instead of 4.6 s. The Search page lists the resources of a geometry type or a length in
  0.7 s instead of 11 to 14 s, and draws the bars of the lengths in 1.6 s instead of 6.9 s. `MIN`,
  `MAX` and `isNumeric` of a number that a `BIND` computed are on this path too
  ([#1692](https://github.com/Matdata-eu/tripletrail/issues/1692)).
