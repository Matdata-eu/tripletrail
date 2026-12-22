- A blank node in the same basic graph pattern as a relation triple (`?a a [] . ?a
  geo:sfIntersects ?b`) no longer merges the rows that differ in it alone: the query gives one
  row per match, as SPARQL asks.
