- **A mapping on a server names its database, and gives no address.** This is about `lift` steps in the
  pipelines of workspaces. Where a mapping there has the address of a database (`d2rq:jdbcDSN`, or
  `access:` in YARRRML), start the server with `--fx-connection rail=postgresql://reader:…@host/db`,
  put `rail` in the mapping in place of the address, and take the user name and password out of it.
  Such a lift reads at most `--fx-max-rows` rows (100,000) and `--fx-max-bytes` bytes per query:
  raise these for larger tables. The caller must be one who may query a dataset without limits,
  also for the database of `TRIPLETRAIL_DATABASE`, which is now read in a read-only transaction.
  `tripletrail lift`, `tripletrail pipeline run` and the Python package work as before.
