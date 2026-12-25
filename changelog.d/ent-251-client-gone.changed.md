- **Change in behaviour:** on Linux, a query stops when its client closes the connection, on every
  service (SPARQL, explain, RDF4J, REST, GraphQL, search, MCP), as map and OGC API requests already
  did. An update stops too unless it has started to commit: it writes everything or nothing. A
  client that closes only its sending side while it waits counts as one that left: keep the
  connection open both ways until the answer is in.
