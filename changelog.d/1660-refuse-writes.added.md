- A dataset can refuse the writes that break its shapes (#1660). With `POST
  /$/datasets/{name}/on-violation?onViolation=refuse`, a SPARQL Update, RDF Patch or Graph Store
  request that adds a violation answers `422` with the violations, as JSON or as a SHACL report,
  and writes nothing. Violations that were there before don't count, warnings never refuse, and
  a caller who may not read everything sees only the nodes they wrote or may read. The default,
  `flag`, changes nothing. See
  [Refuse writes that break the shapes](docs/guide/06-validation-and-reasoning.md#refuse-writes-that-break-the-shapes)
  and [the reference](docs/server.md#refusing-writes-that-break-the-shapes).
