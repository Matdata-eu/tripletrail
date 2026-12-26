- `st:ST_SharedPaths` and `st:ST_WrapX` count a part of a line that runs back over itself once, as
  PostGIS does. `st:ST_Node` and `st:ST_UnaryUnion` already do since #2347 (#2358).
