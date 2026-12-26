- Geometry functions stop at the query's timeout, and hold no more than the query's memory limit
  (at most 1 GiB per call): relations, distances, unions, intersections, differences, buffers,
  validity checks and simplifying, also in spatial joins (enterprise #288).
