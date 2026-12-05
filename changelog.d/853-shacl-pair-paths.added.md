- SHACL 1.2 property pair constraints with a path (#853): `sh:equals`, `sh:disjoint`,
  `sh:lessThan` and `sh:lessThanOrEquals` take any property path as the other side, and
  `sh:subsetOf` checks that each value is also a value of another path. Seven more SHACL 1.2
  Core tests pass. See [validation](docs/validation-and-reasoning.md#shacl-validation).
