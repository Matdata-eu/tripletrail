- The cluster functions (`st:ST_ClusterDBSCAN`, `st:ST_ClusterWithinWin`, `st:ST_ClusterKMeans` and
  the others) compared the raw numbers of geometries in two coordinate systems. They now give no
  value for them, and they and the aggregates (`st:ST_Extent`, `geof:aggUnion`, …) send the
  warning that names both systems (#2249).
