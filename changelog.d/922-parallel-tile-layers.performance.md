- The layers of a busy low-zoom `all` tile are drawn at once on the `--query-threads` pool
  (#922), with the same bytes. RINF's eight countries, no tile cache, 4 cores: the p95 of the
  z5 tiles of every class from 39 ms to 26 ms, of the z6 tiles from 22 ms to 17 ms. See
  [vector tiles](docs/server.md#vector-tiles).
