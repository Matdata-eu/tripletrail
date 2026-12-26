- `st:ST_HausdorffDistance` measures from each vertex to the nearest point of the other geometry, as
  PostGIS does. It measured to the nearest vertex only, so the same shape drawn with one more vertex
  was at a distance. It takes PostGIS's optional third argument, `densifyFrac` (#2213).
