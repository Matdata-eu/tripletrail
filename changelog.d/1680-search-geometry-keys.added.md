- A search filters and counts by the geometry itself (#1680): `/search/results` and
  `/search/values` take the keys `@geometry` (its type, or `missing` for the resources without
  one), `@length` in metres and `@area` in square metres, whatever the coordinate system of the
  data. `@length` and `@area` also come in buckets. See
  [The search builder](docs/server.md#the-search-builder).
