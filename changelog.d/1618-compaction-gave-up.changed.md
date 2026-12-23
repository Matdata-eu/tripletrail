- A compaction that gave up no longer reports success (#1618): its task in `/$/tasks` ends with
  `"success": false`, and its `message` says why. It changed nothing; ask again later. See
  [the server](docs/server.md#operations), also for datasets that are written to all the time.
