- The flow functions (`pgr_maxFlow` and the others) use an edge both ways with
  `pgr:directed false`, with its `?capacity` where it gives none for the way back. They followed
  each edge only as it was drawn, and could answer 0 (#2024).
