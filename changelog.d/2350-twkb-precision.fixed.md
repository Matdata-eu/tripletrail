- `st:ST_AsTWKB` without a precision keeps 5 decimals of a geometry in degrees, as PostGIS does. It
  rounded to whole degrees (#2350).
- `st:ST_RemoveRepeatedPoints` with a tolerance keeps the first and the last point of a line. It
  dropped a line shorter than the tolerance, and the last point next to the one before it (#2354).
