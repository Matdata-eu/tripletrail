- **`GROUP_CONCAT` over a sub-select with `ORDER BY` joins the values in that order**, as Fuseki does.
  `SELECT (GROUP_CONCAT(?stop) AS ?route) { SELECT ?stop { … } ORDER BY ?km }` gave the stops in
  alphabetical order. Without an `ORDER BY` in the sub-select, the order is still open
  ([#2575](https://github.com/Matdata-eu/tripletrail/issues/2575)).
