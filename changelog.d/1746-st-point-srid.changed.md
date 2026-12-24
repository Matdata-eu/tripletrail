- **`st:ST_Point(x, y, srid)` gives a 2D point in that SRID**, as PostGIS does. The third argument
  was read as a height before, so the point had a Z and no reference system. For a height, use
  `st:ST_MakePoint(x, y, z)`, which is unchanged, or `st:ST_PointZ(x, y, z, srid)`. ([#1746](https://github.com/Matdata-eu/tripletrail/issues/1746))
