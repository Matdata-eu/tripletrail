- `SERVICE` calls of a server to itself (its own address in `--service-allow`) go to `/{ds}/sparql` or
  `/{ds}/query` only, and more of them at once than the server has workers for are refused with 503. Where
  a query names `/{ds}`, write `/{ds}/sparql`. See
  [federated queries](docs/server.md#federated-queries).
