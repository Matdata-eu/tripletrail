- Measures across 180 degrees: `geof:metricArea` of a polygon that crosses the meridian was that of
  the rest of the earth, and `geof:distance` from a point to a polygon on the other side of it was
  too large. An edge between two longitudes more than 180 degrees apart now goes the short way
  round, as in PostGIS's `geography`. Relations, `bbox` and `area` filters still take a wide box as it
  is drawn (#2348).
