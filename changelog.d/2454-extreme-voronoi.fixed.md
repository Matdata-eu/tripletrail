- `ST_VoronoiPolygons` and `ST_VoronoiLines` have no answer for points so close together or so far
  apart that the distances between them can't be computed, instead of a wrong or failing one
  (#2454).
