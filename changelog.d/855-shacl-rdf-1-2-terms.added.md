- SHACL 1.2 Core for RDF 1.2 data (#855): `sh:reifierShape` and `sh:reificationRequired`
  check the reifiers of the statements a property shape reads, `sh:nodeKind sh:TripleTerm`
  accepts triple terms, and `sh:uniqueLang` keeps a base direction apart (`@ar--ltr` and
  `@ar--rtl`). Five more SHACL 1.2 Core tests pass (155 of 173 with #856). See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
