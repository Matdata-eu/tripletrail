- `st:ST_VoronoiPolygons` gives one cell for every distinct point. It left cells out for some points
  on a raster, without a message, and gave no value for two points or points in a row.
  `st:ST_VoronoiLines` no longer gives a line without a length for the corners of a square. With a
  third argument the diagram fills at least the area it fills without one, as in PostGIS (#2206).
