- The union of a group (`geof:aggUnion`, `st:ST_UnionAgg`, `st:ST_MemUnion`) also merges lines and
  points, as PostGIS does: a stretch that several lines share counts once, equal points are one,
  and the part of a line inside a polygon is left out. Lengths over the result were too large.
  `st:ST_UnaryUnion` and `st:ST_Node` are much faster for many lines, and `st:ST_UnaryUnion` no
  longer keeps a stretch of a line that runs along a merged polygon's edge (#2347).
- The aggregates `geof:aggUnion`, `geof:aggConvexHull`, `geof:aggConcaveHull`, `st:ST_UnionAgg`,
  `st:ST_MemUnion`, `st:ST_CollectAgg`, `st:ST_PolygonizeAgg` and `st:ST_ClusterIntersecting`
  keep the heights (Z) of their input (#2352).
