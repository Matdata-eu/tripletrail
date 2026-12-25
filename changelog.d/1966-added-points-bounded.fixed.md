- A GeoSPARQL function of two geometries in different coordinate systems does a bounded amount of work
  for every geometry. `st:ST_Segmentize` gives no value when it would add more than 10 million points
  (#1966).
