- A GeoSPARQL function of two geometries in different coordinate systems no longer runs for minutes, or
  out of memory, for a line that goes to and fro many times or has coordinates that are not on earth.
  `st:ST_Segmentize` gives no value when it would add more than 10 million points (#1966).
