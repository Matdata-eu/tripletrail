- The OGC API queryables mark `"readOnly": true` on each property a Part 4 write cannot change
  (#1097): one whose path is not one predicate or its inverse, and every property of a class
  the REST API does not have. QGIS then neither offers those fields for editing nor sends them
  on save, where a changed value was refused with 422. See
  [OGC API – Features](docs/server.md#ogc-api--features).
