- A path or a blank node from a feature to a computed property of its geometry, as
  `?f geo:hasGeometry/geo:hasMetricLength ?l` or `?f geo:hasGeometry [ geo:hasMetricArea ?a ]`,
  gives each feature its own value. It gave every feature the values of all geometries; the form
  with a variable for the geometry was right (#1743).
