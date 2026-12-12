- A read replica whose dataset was replaced or detached no longer stops following silently
  (#1145): it says so on standard error, and `/$/status` shows its `state` as `stopped` with the
  reason. See [replication](docs/server.md#read-replicas).
