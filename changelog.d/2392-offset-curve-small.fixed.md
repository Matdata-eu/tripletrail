- `st:ST_OffsetCurve` draws round corners and leaves out the loops in sharp bends, as PostGIS does;
  `'join=mitre'` gives square corners. More functions answer as PostGIS: `GeometryType` says
  `POINTM`, `ST_IsClosed` looks at height, collections and empty geometries, `ST_LineMerge` takes
  the rings of polygons, `ST_LocateBetween` and `ST_LocateBetweenElevations` cut polygons,
  `ST_SimplifyPreserveTopology` keeps a closed line closed around an area, and the box operators
  are false for an empty geometry (#2392).
