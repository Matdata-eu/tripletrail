- The shapes edit API sets and removes SHACL Core constraints (#1136): `POST
  /$/datasets/{name}/shapes/edit` takes `{"shape", "path", "constraint": "minCount", "value":
  1}` beside the reader settings, for every SHACL Core constraint of a property shape, the
  severity and message of a node or property shape, and `sh:closed` with
  `sh:ignoredProperties`. Lists are JSON arrays, `null` removes a constraint, and a wrong value
  answers `400` naming it. A pack's or generated shape is changed in the dataset's own refining
  file only, so its other constraints still apply. The outline gives each shape's constraints,
  and `…/shapes/form` their fields with help text. See
  [the shapes editor](docs/server.md#the-shapes-editor).
