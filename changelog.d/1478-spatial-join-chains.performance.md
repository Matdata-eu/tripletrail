- A spatial join after another join, or a cycle of spatial relations, uses the index (#1478):
  each relation of a FILTER, or of relation triples (`?a geo:sfIntersects ?b . ?b
  geo:sfIntersects ?c`), gets its own block, probed with the geometries an earlier block binds,
  and the relation closing a cycle is joined on both its variables. On 5,000 squares, a chain of
  two `sfIntersects` takes 0.45 s and the triangle 0.7 s (both timed out at 30 s), and the chain
  from 10 seed features 10 ms (was 2.6 s).
