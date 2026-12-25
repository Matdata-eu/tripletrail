- A compatibility rule can say that a missing value leaves the answer open, with
  `compat:whenMissing compat:Unknown` (#941). `tt:compatibilityReport` has a new column,
  `tt:result`, that tells `unknown` from `fail` (and `pass`, on the steps of a route), and a
  route takes such an edge, or with `tt:unknown "fail"` avoids it: one rules graph gives both
  the routes that may be possible and those the data vouches for.
