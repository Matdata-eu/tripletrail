- `sh:defaultValue` now takes part in validation, as SHACL 1.2 says (#858): it is a property
  shape's value node when the path reaches none and `sh:values` gives none. In SHACL 1.0 it was
  only a hint for forms, so a shape that has one can report differently: a property with
  `sh:minCount 1` and a default no longer reports a missing value, and a default that breaks
  another constraint of the shape (`sh:datatype`, `sh:maxInclusive`, …) now reports it. See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
