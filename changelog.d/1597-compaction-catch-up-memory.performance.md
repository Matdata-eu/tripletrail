- An online compaction catches up with the writes made meanwhile in a small, fixed amount of
  memory. It read the log of those writes whole and decoded it in memory, about ten times its
  size after a large commit (#1597).
