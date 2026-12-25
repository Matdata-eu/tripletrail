- An own SHACL shape that gives a property an `sh:order` no longer takes it out of the map's filters,
  **Colour by** and the items of OGC API Features. Property shapes of the same path are read as one: what
  the own shape says goes first, and the facet, the type and the unit come from the generated shape
  unless the own one gives them (#2013).
