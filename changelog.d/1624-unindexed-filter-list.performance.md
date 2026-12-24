- The map's feature list (`/{ds}/tiles/features`) of a large area is also fast with a filter that
  the map's facet index does not hold, such as a text facet: past 50,000 features in the area it
  ran one query over all of them, which could take several seconds (#1624). A drawn area and a
  search beside such a filter are tested in the index too.
