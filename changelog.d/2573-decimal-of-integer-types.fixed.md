- `xsd:decimal()` of an `xsd:int`, an `xsd:long` or another type derived from `xsd:integer` gives
  the number, as Fuseki does. It gave no value, so a `FILTER` on it dropped the row. The casts to
  integer types and the numeric `fn:`, `math:` and `afn:` functions also read integers of up to 128
  bits, and those functions give no value for a literal outside its type, such as
  `"300"^^xsd:byte` (#2573).
