- `pgr_drivingDistance` and `pgr_withPointsDD` return `pgr:depth`, the number of edges from the
  start, and take `pgr:equicost true`, which gives every vertex to its nearest start only, as in
  pgRouting 3.6 (#2548).
