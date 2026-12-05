- SHACL 1.2 `sh:values` and `sh:defaultValue` with constant values (#858): `sh:values` adds
  IRIs and literals to a property shape's value nodes, and `sh:defaultValue` is the value node
  when there is no other. `sh:defaultValue` now takes part in validation, as SHACL 1.2 says.
  Two more SHACL 1.2 Core tests pass. See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
