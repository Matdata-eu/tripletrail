- **Map and Search:** a feature whose geometry is empty or cannot be read, or a line between ends of
  which one is, went missing from the filtered counts of `/{dataset}/tiles/facets` and from the list of
  a text search once the map was warm. It counts in `features`, as it did before the warm-up and
  without a filter, so that `features` and `unlocated` add up to the total of `/tiles/features`
  (#2536).
