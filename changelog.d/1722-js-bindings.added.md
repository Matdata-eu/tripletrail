- The JavaScript client takes values for the variables of a query or an update:
  `kg.select(query, { bindings: { code: literal(userInput), station: iri("https://…") } })`. They are sent
  as `$name` parameters, never written into the query's text. An option that a call doesn't have,
  such as a misspelt one, is now a `TypeError`; it was ignored (#1722). See
  [the JavaScript client](docs/library.md#javascript-client).
