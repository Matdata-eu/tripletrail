- `geof:metricLength`, `metricArea`, `metricPerimeter`, `metricSize`, their forms with a unit, the
  `geo:hasMetricLength` family and `st:ST_LengthSpheroid` gave the raw numbers of a coordinate
  system that TripleTrail does not know as metres, degrees included. They now give no value, as
  `geof:distance` does, with a warning that names the system. In a system whose unit is not the
  metre, such as US survey feet, they now convert to metres (#2248).
