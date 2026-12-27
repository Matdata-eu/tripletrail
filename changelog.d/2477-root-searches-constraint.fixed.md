- The searches from a root vertex (`pgr_breadthFirstSearch`, `pgr_depthFirstSearch`, the
  `pgr_kruskal…` and `pgr_prim…` ones, `pgr_lengauerTarjanDominatorTree`) leave out the edges that
  `tt:constraint`, `tt:shapes` or `tt:vehicle` rejects; they ignored these without a message (#2477).
- A routing function answers `400` for a parameter of another function, such as `tt:departure` on
  `tt:route`, which it ignored without a message (#2477).
