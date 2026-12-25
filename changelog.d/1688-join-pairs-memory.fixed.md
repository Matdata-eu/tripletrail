- A GeoSPARQL join of two classes stops with 503 as soon as its pairs pass `--query-memory`
  (#1688). It first collected all of them, and past 134 million values it started again another
  way, so a join of hundreds of millions of pairs could take many times the limit.
