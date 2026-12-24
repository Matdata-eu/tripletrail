- `/$/datasets/{name}/validate` and `…/infer` answer `404` with the graph's name when the shapes
  graph or the data graph does not exist (#1709). They answered that the data conforms, or that
  nothing is inferred, so a misspelt name looked like valid data. See
  [validation](docs/server.md#validation-and-inference).
