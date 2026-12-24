- The Search page has a **Geometry** facet for a class with geometries (#1680): the types with
  their counts, the resources with no geometry, and the length of lines and the area of polygons
  as bars with a range. For programs, `/search/results` and
  `/search/values` take the keys `@geometry` (its type, or `missing` for the resources without
  one), `@length` in metres and `@area` in square metres, whatever the coordinate system of the
  data. `@length` and `@area` also come in buckets. See
  [The search builder](docs/server.md#the-search-builder).
