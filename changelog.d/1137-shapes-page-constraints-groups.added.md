- The Shapes page edits a shape's SHACL Core constraints (#1137): the forms of a property and
  of the node shape end in a Constraints block, with a **+ Constraint** menu built from the
  editor shapes, a Datatype pick list of the XSD and GeoSPARQL literal types with a line on
  each, the server's message next to a value it refuses, and keyboard use throughout. Property
  groups are made, renamed and ordered under the table: `POST /$/datasets/{name}/shapes/edit`
  takes `groups`, and the outline lists them. See
  [the shapes editor](docs/server.md#the-shapes-editor).
