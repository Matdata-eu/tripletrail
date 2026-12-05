- `tt:hasPeriod` over many subjects is about five times faster (#1029): the id executor groups
  each entity's writings on term ids and reads a stored `xsd:date` from its id, instead of
  packing every writing into text and parsing it back. `SELECT ?x ?p` over
  `?x ex:validity/tt:hasPeriod ?p` with 1.5 million generated intervals went from 63 s to
  11.2 s on 4 cores.
  See [the temporal functions](docs/function-matrix.md#d4-temporal-300).
