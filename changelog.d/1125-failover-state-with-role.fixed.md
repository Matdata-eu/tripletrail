- An elected member's `/$/replication/{ds}` no longer says `"role": "leader"` with
  `failover.state` still `following` (#1125): the election sets its state before the take-over,
  and the answer reads it after the role. See
  [automatic failover](docs/server.md#automatic-failover).
