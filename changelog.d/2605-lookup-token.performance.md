- Queries that look things up row by row (`EXISTS`, `OPTIONAL`, joins on a few values) are up to
  16 % faster: a lookup no longer copies six shared counters, but two (#2605).
