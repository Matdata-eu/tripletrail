- The Search page has a **Where** facet for classes with geometries (#1669): pick a place by its
  name, type a point with a radius, or paste WKT or GeoJSON, and choose how the results lie to it
  (meet it, inside it, within a distance, outside it and the other relations of the map). The chip
  reads as a sentence, such as "within 50 m of Brussels-South", and the page's link keeps the
  area. `/{ds}/search/labels` takes `geometry=true`, which gives only the resources with a
  geometry. See [Searching by place](docs/guide/10-maps-and-apis.md#searching-by-place).
