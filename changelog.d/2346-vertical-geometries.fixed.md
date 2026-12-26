- Geometries with vertices above each other, such as a mast, a shaft or a wall, keep every height in
  the 3-D functions: `st:ST_3DLength`, `ST_3DPerimeter`, `ST_3DDistance`, `ST_3DMaxDistance`,
  `ST_3DDWithin`, `ST_3DDFullyWithin`, `ST_3DIntersects`, `ST_3DClosestPoint`, `ST_3DShortestLine`,
  `ST_3DLongestLine`, `ST_3DLineInterpolatePoint` and `ST_LocateBetweenElevations` gave a wrong
  answer. A polygon is a face for them whatever its direction. The functions that rewrite or pick
  vertices, among them `st:ST_Force3D`, `ST_Reverse`, `ST_Simplify`, `ST_Segmentize`,
  `ST_SnapToGrid`, `ST_EndPoint` and `ST_MakeLine`, keep the heights too. `ST_3DLength` and
  `ST_3DPerimeter` of a collection measure its lines and its polygons (#2346).
