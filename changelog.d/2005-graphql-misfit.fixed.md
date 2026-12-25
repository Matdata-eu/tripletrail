- GraphQL: a value that its field's type cannot hold, such as `NaN` or an integer beyond 64 bits,
  gives an error with its path and the value, and no longer `null` without a word. `Int` keeps to
  GraphQL's 32 bits; `xsd:long`, `xsd:unsignedLong` and `xsd:unsignedInt` read as the new scalar
  `Long` (#2005).
