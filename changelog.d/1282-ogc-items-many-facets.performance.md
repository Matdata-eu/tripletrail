- OGC API items pages read each property of their features in a query of its own. A collection
  with many facets, one of them along a path to a value few features share, read that facet for
  every feature of the store: a page of 200 RINF sections of line needed more than the default
  512 MiB of query memory (503) and a page of 100 took 11 s; now 0.1 s, and 1,000 in 0.5 s
  (#1282).
