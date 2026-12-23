- An online compaction catches up with the writes made meanwhile without decoding their whole
  log in memory first. After a large commit that took about ten times the log's size; the
  catch-up now takes about a third of the memory (#1597).
