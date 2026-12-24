- `tt:alternativeRoutes` returns up to `pgr:K` routes that differ from each other (#946), where
  `pgr_KSP` returns near-copies of one route. `tt:max_shared` bounds what a route shares with a
  cheaper one, `tt:max_stretch` how much more it may cost, and `tt:group_by` says which edges
  count as the same, such as all tracks of a line. See
  [alternative routes](docs/routing.md#alternative-routes).
