- An answer says so when a `FILTER` compared a date or time without a timezone with one that has a
  timezone, as `NOW()` has, less than 14 hours apart: that has no value, as in Jena, and the row was
  left out without a word. The warning is in the `TripleTrail-Warning` header, the log, on the Query page,
  in `tripletrail query` and in Python. The documentation says how to write such a filter (#2241).
