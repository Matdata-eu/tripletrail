- SHACL 1.2 list constraints (#725): `sh:memberShape`, `sh:minListLength`, `sh:maxListLength`
  and `sh:uniqueMembers` check values that are RDF lists, and only a well-formed list passes
  them. Shapes graphs can now be checked against the SHACL 1.2 draft's SHACL-for-SHACL shapes,
  and ten more W3C SHACL 1.2 tests pass (124 of 173). See
  [SHACL validation](docs/validation-and-reasoning.md#shacl-validation) and the guide's
  [Check lists](docs/guide/06-validation-and-reasoning.md#check-lists).
