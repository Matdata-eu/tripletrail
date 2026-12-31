- **R2RML mappings on a server read within `--fx-timeout`, `--fx-max-rows` and `--fx-max-bytes`.** This is
  about `lift` steps in the pipelines of workspaces that read the database of `TRIPLETRAIL_DATABASE`.
  Each query there may now take 30 seconds and give 100,000 rows and 100,000,000 bytes, as on the
  connections of `--fx-connection`; a larger one is an error. Raise these options of `serve` for
  larger tables. `tripletrail lift` and `tripletrail pipeline run` have no such limits.
