- Counts per value over one class (`SELECT ?v (COUNT(?x) AS ?n) { ?x a <C> ; <p> ?v } GROUP BY
  ?v`, the query behind most facets) read only the class's part of a property that many classes
  share: 3 to 6 times faster for 37,000 of 329,000 subjects. For a large class, the count is
  shared out over the cores (#1596).
