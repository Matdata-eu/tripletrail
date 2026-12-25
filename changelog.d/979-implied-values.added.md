- A compatibility rule can say what a missing value means where other data tells, with
  `compat:implied` (#979): a road that declares its height limit not applicable passes a rule with
  `compat:whenMissing compat:Fail`, or counts as having a value you give. See
  [Routing](docs/routing.md#when-other-data-tells-what-a-missing-value-means).
