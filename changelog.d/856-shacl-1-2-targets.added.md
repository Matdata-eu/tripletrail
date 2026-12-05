- SHACL 1.2 targets and shape typing (#856): `sh:targetWhere` (the nodes that conform to a
  shape), `sh:shape` in the data (a node naming the shape it should conform to),
  `sh:ShapeClass` (a class that is also a node shape, targeting its instances) and
  `sh:closed sh:ByTypes` (closed over the properties of the node's types and their shapes).
  SHACL 1.2 Core conformance goes from 145 to 150 of 173 tests. See
  [SHACL validation](docs/validation-and-reasoning.md#shacl-validation).
