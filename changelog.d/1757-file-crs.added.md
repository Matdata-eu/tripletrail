- A shapefile's `.prj` and a GeoJSON file's `crs` now give the coordinate system of the lifted
  geometries, where `geo.crs` does not. Before, projected coordinates were silently taken as
  longitudes and latitudes. A system that is not recognised is never guessed: `tripletrail lift`,
  a pipeline and the Import page then warn, as they do for coordinates that cannot be longitudes
  and latitudes. A lift that relied on the old answer keeps it with `geo.crs=CRS84` (#1757).
