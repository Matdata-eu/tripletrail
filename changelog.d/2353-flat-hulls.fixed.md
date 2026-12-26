- The convex and concave hull of points on one line is that line, and of one point that point, as in
  PostGIS. They were polygons with a ring of two or three points, which other programs refuse. This
  covers `geof:convexHull`, `geof:concaveHull`, their `st:` functions and the aggregates.
  `st:ST_SimplifyVW` keeps four points in an outer ring, leaves out holes that have fewer left, and
  now also simplifies the members of a collection (#2353).
