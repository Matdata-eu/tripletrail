- Compatibility messages read as a person would write them (#1055): `pgr:message` of
  `rail:compatibilityReport` names the rule by its `rdfs:label` (or else its paths) and gives
  the vehicle's value and the edge's, such as `Nominal track gauge: the vehicle needs 1435, the
  edge has 1668`; a rule's own `sh:message` is used as it is. `pgr:value` and
  `pgr:vehicle_value` are unchanged. See [routing](docs/routing.md#compatibility-shacl).
