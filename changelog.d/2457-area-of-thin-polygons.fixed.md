- The area in square metres of a thin polygon in longitude and latitude, such as the overlap of
  two neighbouring areas, could come out as the area of the whole Earth, and a thin hole could
  make an area negative. This holds for `geof:metricArea`, `geof:area` and the functions that use
  them (#2457).
