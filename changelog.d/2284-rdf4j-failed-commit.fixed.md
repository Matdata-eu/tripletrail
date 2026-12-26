- After a commit that failed on the RDF4J API, the client's rollback succeeds, so the connection
  stays usable and the cause is shown. A `LOAD` in a transaction is refused when it is added
  (#2284).
