- `geof:intersection` and `ST_Intersection` have what two geometries share where they only touch: the
  common border of two parcels is a line, and a corner they share a point, where the answer was
  empty. An intersection of polygons that overlap in one place and touch in another is now a
  collection of polygons and lines, as in PostGIS; `ST_CollectionExtract(…, 3)` keeps the polygons
  (#2345).
- The four set operations take a `GEOMETRYCOLLECTION` as an argument, which gave no value (#2349),
  and a part of a line that is there twice counts once.
- An intersection or a difference of a small polygon with a very large one is as exact as between
  polygons of one size, and a new corner is where two edges cross to the last digit, `1.6` where it
  was `1.5999999940395355` (#2360).
