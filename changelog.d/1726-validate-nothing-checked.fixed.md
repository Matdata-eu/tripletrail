- `tripletrail validate` warns when it checked nothing (#1726): the shapes files hold no shapes, no
  shape has a target, or a shape matched no data. Its last line counts the shapes and focus nodes
  that were checked. The exit status stays 0. In Python, `Engine.validate` raises a `ValueError`
  for a graph that does not exist, where it answered that the data conforms. See
  [SHACL validation](docs/validation-and-reasoning.md#shacl-validation).
