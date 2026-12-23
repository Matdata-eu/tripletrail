- After a large write, the spatial index compares the changed geometries by id and reads only
  those that are new or gone (#1595). A `MOVE` or `COPY` of a graph decodes none of them. With
  1 million polygons and the index built, `MOVE` takes 18 s (was 36 s) with a peak of 0.8 GB of
  extra memory (was 2.3 GB), `COPY` 17 s (was 30 s) and `DROP GRAPH` 6 s (was 24 s). Inserting
  1 million new polygons takes 33 s (was 43 s), with 0.9 GB instead of 1.9 GB.
