- OGC API – Features Part 4 (#1087): `POST`, `PUT`, `PATCH` and `DELETE` on a collection's
  features, `OPTIONS` with the methods the caller may use, and an `ETag` per feature that
  `If-Match` checks (412), so QGIS 3.32 or later edits a dataset as a layer. A write is a REST
  API write (same keys, access checks, shape checks, audit log, `dry=true`), and the geometry is
  written through the shape's first geometry way in the CRS of the literal it replaces. See
  [OGC API – Features](docs/server.md#ogc-api--features) and
  [Edit a layer in QGIS](docs/guide/10-maps-and-apis.md#edit-a-layer-in-qgis).
