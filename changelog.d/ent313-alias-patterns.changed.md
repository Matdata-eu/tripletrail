- A `prefix*` pattern in the access configuration, or in the `datasets` of a key or user, counts for
  an alias by the dataset it points to, as the guide says. An alias with an entry of its own keeps
  that entry's policies, and its admins need the dataset too. To check when upgrading: a pattern
  meant for aliases only (`live-*` for aliases of `v1` and `v2`) no longer reaches the datasets
  behind them, so name such an alias exactly or cover the datasets; and a key or user in
  `tripletrail:admin` whose `datasets` names only an alias reads through it, but no longer writes
  or administers, so name the dataset as well.
