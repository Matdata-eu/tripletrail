- `geof:sfCrosses`, `sfTouches`, `sfOverlaps`, `geof:relate` and `st:ST_Relate` with a multipolygon
  of many parts read only the parts near the other geometry, and a line that lies clear of the edges
  or goes through one needs no full calculation. A large second geometry in another coordinate system
  is transformed once, not for every row (#2273).
- `st:ST_Relate` and `geof:relate` of a line that crosses itself on the edge of an area no longer say
  that the line runs along that edge (#2273).
