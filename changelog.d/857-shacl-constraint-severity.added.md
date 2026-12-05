- SHACL 1.2 Core severities (#857): one constraint can have its own `sh:severity` or be
  `sh:deactivated` through an RDF 1.2 annotation of its triple
  (`sh:datatype xsd:integer {| sh:severity sh:Warning |}`), results of severity `sh:Debug` or
  `sh:Trace` leave the data conforming, and `ReportWriter::with_conformance_disallows` writes
  `sh:conformanceDisallows`. Six more SHACL 1.2 Core tests pass (161 of 173 with #855 and
  #856). See [validation](docs/validation-and-reasoning.md#shacl-validation).
