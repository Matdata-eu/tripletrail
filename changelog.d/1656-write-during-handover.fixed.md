- With automatic failover, a REST, batch, GraphQL or OGC API Features write can no longer land on
  a server that has just stopped being the leader (#1656). It is refused, as a SPARQL update is.
  Before, a write that arrived at the very moment of the hand-over could stay in that server's
  copy only.
