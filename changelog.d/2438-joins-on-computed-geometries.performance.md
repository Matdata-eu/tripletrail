- A spatial join on a computed geometry, such as "the centroid of the building lies in the parcel",
  stays fast above 10,000 rows (#2438): it takes about twice as long as the join on the stored
  geometries, where it tested every pair before. Both geometries may be computed, and the
  geometries that a sub-select or a grid service gives go through the spatial index too.
