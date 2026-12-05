- `tt:hasPeriod` over many subjects is about seven times faster (#1029): the id executor groups
  each entity's writings on term ids and reads a stored `xsd:date` from its id, instead of
  packing every writing into text and parsing it back. `?x ex:validity/tt:hasPeriod ?p` over
  1.5 million generated intervals went from 63 s to 8.6 s on 4 cores. See
  [the temporal functions](docs/function-matrix.md#d4-temporal-300).
