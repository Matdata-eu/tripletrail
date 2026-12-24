- **A new geometry is kept in the coordinate system of its class.** A feature added through the
  OGC API (from QGIS, say) or a CSV import to a class whose geometries are all in one system, such
  as Belgian Lambert 72, is now written in that system rather than in WGS 84. A class with
  geometries in several systems, or with none, still gets WGS 84, and a geometry that replaces
  another keeps that one's system. A geometry the system cannot hold is refused with 422 and the
  system's name. A collection's `storageCrs` no longer says CRS84 for data kept in another system.
  ([#1747](https://github.com/Matdata-eu/tripletrail/issues/1747))
