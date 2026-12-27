- **`pgr_bellmanFord` and `pgr_edwardMoore`: a negative cost closes the edge in that direction**,
  as in pgRouting and in every other function (#2543). They took it as a cost below zero, so data
  that closes a direction with -1 gave routes over closed edges. With the edges 1-2 (cost 10), 2-3
  (cost -1) and 1-3 (cost 20), the route from 1 to 3 is now 1, 3 with cost 20; it was 1, 2, 3 with
  cost 9.
  If you used negative costs on purpose: no function takes them any more. Adding one amount to
  every cost, so that none is negative, keeps the cheapest route only among routes with as many
  edges.
