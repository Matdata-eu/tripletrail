- A `GRAPH ?g { … }` after a `VALUES` block, with a filter on the graph name such as
  `FILTER(!STRSTARTS(STR(?g), "urn:…"))`, is looked up from the block's rows in each graph
  (#1200), instead of read over every named graph first. On 6 million quads in 101 graphs it
  went from 0.9 s (`?f a ?c`) and 4.2 s (`?f ?p ?o`) to 0.25 s, the same as with
  `#pragma tt.id-rewrites off`.
