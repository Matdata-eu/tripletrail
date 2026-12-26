- The union of a set of polygons no longer depends on the direction their rings are drawn in.
  `geof:aggUnion`, `st:ST_UnionAgg`, `st:ST_MemUnion`, `st:ST_CoverageUnion` and `st:ST_UnaryUnion`
  left out or subtracted polygons drawn the other way round, and filled holes drawn as their outer
  ring, so areas came out wrong without a message. Data from shapefiles and GeoJSON together has
  both directions (#2310, #2275).
