- `pgr_dijkstraVia` and `pgr_withPointsVia` take `pgr:U_turn_on_edge false`, which they ignored.
  With it, `pgr_trspVia` turns back where that is the only way, as pgRouting does; it left the leg
  out (#2542).
