- **`ASK`, `EXISTS` and a query with `LIMIT` no longer find a row in `GRAPH ?g { … }` that the query
  without them doesn't have.** It took an `OPTIONAL` and another pattern that share a variable, such as
  `GRAPH ?g { OPTIONAL { ?g ex:next ?e } ?e ex:name ?n }`
  ([#2585](https://github.com/Matdata-eu/tripletrail/issues/2585)).
