- A `UNION` after the pattern that binds its subject, with a branch through an RDF list
  (`?op era:netReference ?ref . { … } UNION { ?ref era:includes/rdf:rest*/rdf:first/… ?e }`),
  starts that branch from the bound subject again (#1111). The planner sized `rdf:rest*` as a
  tree and started the branch from the far end of the path, over the whole store, once for each
  row: on public RINF data it ran past two minutes and now takes 0.4 s, as the query split into
  one `GRAPH` block per branch does. See [Cost model](docs/architecture.md#52-cost-model-).
