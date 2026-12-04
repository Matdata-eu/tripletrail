- Compiled vehicle compatibility shapes keep their rule (#951): each `compat:Rule`'s shapes
  carry an `sh:message` from the rule and the vehicle's values (`vehicle height 4.0 > edge
  maxheight`), so `rail:compatibilityShapes` shows why a shape is there; in
  `tripletrail-shacl`, `compat::Compiled::source_of` maps a validation result back to its rule
  and `Validator::report_foci` reports on a list of focus nodes. First step of the route
  compatibility report (#864). See [routing](docs/routing.md#compatibility-shacl).
