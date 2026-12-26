- The searches from a root vertex (`pgr_breadthFirstSearch`, `pgr_depthFirstSearch`, the
  `pgr_kruskal…` and `pgr_prim…` ones, `pgr_lengauerTarjanDominatorTree`) leave out the edges that
  `tt:constraint`, `tt:shapes` or `tt:vehicle` rejects; they ignored these without a message (#2477).
