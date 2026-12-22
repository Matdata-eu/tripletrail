- **Enterprise: a new audit log needs a licence that covers `audit`** (enterprise#228). Before
  upgrading a server that starts a fresh `--audit-log` file (a new install, or a log rotated by
  hand), check that its licence lists `audit` (`tripletrail license inspect`): without one it no
  longer starts. A log that is already running goes on as before, with a warning while the
  licence does not cover it. See [TripleTrail Enterprise](docs/enterprise.md#audit-log).
