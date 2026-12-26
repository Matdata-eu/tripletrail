- The relations of a geometry collection with members of different kinds, such as `st:ST_Contains`,
  `geof:sfWithin`, `st:ST_Overlaps` and `st:ST_Relate`, are right: the collection counts as the union
  of its members. `ST_Contains` could be true for a polygon that no member contained (#2391).
