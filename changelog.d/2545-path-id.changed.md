- **`pgr:path_id` counts as in pgRouting** (#2545). `pgr_KSP` and `pgr_withPointsKSP` number the
  paths on over all starts and ends: two starts, one end and `pgr:K 2` give 1, 2, 3, 4, where they
  gave 1, 2, 1, 2. So grouping by `?path_id` no longer mixes the paths of two starts. If you used
  the number as the rank of a path, `MIN(?path_id)` per start and end gives where to count from.
  In `pgr_dijkstraVia`, `pgr_trspVia` and their forms with points, a leg keeps its number when one
  before it has no path: without a way for the first of two legs, the other one is 2, where it was
  1.
