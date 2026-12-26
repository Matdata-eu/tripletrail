- `st:ST_Split` cuts polygons by lines, and leaves a geometry whole when the blade is empty.
  `st:ST_Envelope` and `geof:envelope` of points or lines that lie on one upright or level line give
  a line, and those of one place a point. `st:ST_Subdivide` cuts through corners, which gives as many
  pieces as PostGIS (#2392).
