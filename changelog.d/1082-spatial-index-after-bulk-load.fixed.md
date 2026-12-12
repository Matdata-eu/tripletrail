- After a bulk load, the server builds the spatial index again until it is kept (#1082): a
  background build that failed, or that writes overtook, was not tried again, so `/$/ready`
  answered `503` until a spatial query built the index. It is retried after 1 s, then up to
  every 60 s, with a line on standard error. See
  [the server](docs/server.md#main-options).
