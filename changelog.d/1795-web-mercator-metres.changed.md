- What is asked in metres of a geometry in Web Mercator (EPSG:3857) is now measured on the ground,
  as for CRS84: `geof:distance`, `geof:metricLength`, `geof:metricArea`, `geof:metricPerimeter`,
  `geof:metricSize`, their forms with a unit, `geof:buffer`, `st:ST_DistanceSphere`,
  `st:ST_DWithinSphere` and `st:ST_LengthSpheroid`. Before, they gave the units of the projection
  as metres: 59% too much for a distance in Belgium, and another answer with the two geometries
  the other way round (#1795).
