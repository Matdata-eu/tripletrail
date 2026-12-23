- The map's feature list (`/{ds}/tiles/features`) of a large area with a facet filter or a named
  graph no longer runs a query over the area's features once the map is warmed up: the filters are
  tested in the map's facet index, as its facets do (#1619). Since 0.7.0 such a list could take
  several times longer, once that query passed its share of the query memory.
