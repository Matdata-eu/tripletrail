- Functions that gave nothing for geometry types that PostGIS takes now have a value for them:
  `st:ST_Reverse`, `ST_StartPoint` and `ST_MaximumInscribedCircle` for every type,
  `ST_ClosestPoint` and `ST_FrechetDistance` between any two geometries, `ST_ClipByBox2D` for points
  and collections, `ST_FilterByM` without M, `ST_CollectionExtract` without a dimension,
  `ST_SwapOrdinates` with the names of two ordinates, `ST_Scale` by a point, about a point or with
  a third factor, and `ST_Translate` with a third distance. `ST_IsValid` is false for a point that is
  not a number. `ST_ChaikinSmoothing` also smooths the members of a collection and, as PostGIS
  does, adds no points next to the ends of a line. `ST_ShortestLine` of two lines that cross is
  the point where they do. `ST_LargestEmptyCircle` may lie inside a polygon, as in PostGIS (#2351).
