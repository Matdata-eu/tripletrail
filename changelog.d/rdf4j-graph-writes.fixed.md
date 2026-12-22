- The RDF4J API refuses statement writes, updates and transactions from a caller that may write
  only some graphs (`sg:writeGraph`), as the access documentation says; it answers that caller's
  reads as before.
