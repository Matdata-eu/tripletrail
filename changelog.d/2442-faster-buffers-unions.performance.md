- Buffers, unions and Voronoi cells of detailed coastlines and borders are up to nine times as fast
  as in the first builds of 1.0, and at most about twice as slow as in 0.7.1. The same buffer has the
  same corners each time, and a buffer in metres of a wide shape has fewer. Voronoi cells of points
  nearly in a row are exact: some were off by a few percent (#2442).
