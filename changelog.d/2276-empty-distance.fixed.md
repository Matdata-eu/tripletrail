- An empty geometry was at distance 0 from everything, so `st:ST_DWithin` found it near any point.
  As in PostGIS, a distance to it now has no value and `st:ST_DWithin`, `ST_DWithinSphere` and
  `ST_DFullyWithin` are false; `geof:distance` has no value either. `st:ST_Length` of a polygon is 0
  (it was the perimeter), and `st:ST_Perimeter` counts the polygons in a collection (#2276).
