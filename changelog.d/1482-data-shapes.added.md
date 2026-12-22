- **Shapes in the data are read in place** (#1482): SHACL node shapes in any graph of a dataset
  (a model delivered with its shapes) are a layer of their own, between a pack and the own set,
  with no import step. An update that changes one changes what the readers read at once, a
  caller reads only the shapes of graphs they may read, and with only the classes with shapes
  shown a dataset can run on its data's shapes alone. See
  [shapes in the data](docs/server.md#shapes-in-the-data).
