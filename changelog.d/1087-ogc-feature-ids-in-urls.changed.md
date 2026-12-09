- OGC API Features ids (#1087): `%`, `#` and `?` in a feature's id are percent-encoded
  (`https://example.org/rail%23LV`), so a client that appends the id to the items' URL as it
  is, as QGIS does to edit a feature, no longer loses the IRI's fragment. See
  [OGC API – Features](docs/server.md#ogc-api--features).
