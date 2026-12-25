- `/$/ready` no longer answers 503, and the Server page no longer says "building", while a write
  or a query uses a spatial index that is already built. A load balancer or Kubernetes could take
  a server that gets many geometry writes out of service for it (#1999).
