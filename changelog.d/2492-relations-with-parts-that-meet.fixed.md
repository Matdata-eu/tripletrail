- Relations with a multipolygon whose parts share an edge or overlap, such as a zone made of tiles,
  take it as one area: a building across two tiles is within the zone. The named relations and
  `st:ST_Relate` gave different answers for such an area, and a point in two parts was outside.
  A line from one polygon of a collection straight into the next is within the collection (#2492).
