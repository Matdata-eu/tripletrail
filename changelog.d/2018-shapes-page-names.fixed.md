- Shapes page: shapes inside another shape, such as the members of `sh:or`, are no longer listed as
  "(unnamed shape)" (#2018). A shape without a label is named by its IRI, with its class next to it,
  so that several shapes of one class differ, and a deactivated shape says so in the tree (#2089).
- Shapes page and `shapes/edit?validate=true`: each validation result has the `sh:message` of its
  shape, for SPARQL constraints too (#2026).
