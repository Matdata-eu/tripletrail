- `st:ST_Union(?g)` and `st:ST_Collect(?g)` with one argument are the aggregates in `SELECT` and
  `HAVING`, as in PostGIS and as `st:ST_MakeLine(?g)` was already. `ST_Union(?g)` gave a row without
  a value for every row. The names with `Agg` stay, and so do the functions of two geometries (#2242).
- The log says it when a query calls a `st:`, `geof:` or `tt:` function with a number of arguments it
  does not take, as it does for an unknown function. Such a call has no value (#2242).
