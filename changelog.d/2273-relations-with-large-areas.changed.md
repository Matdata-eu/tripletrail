- `geof:sfTouches`, `sfOverlaps`, `geof:relate`, `st:ST_Relate` and the other relations of polygons
  with a large polygon or a multipolygon of many parts read only what lies near the other geometry. A
  large second geometry in another coordinate system is transformed once, not for every row (#2273).
