- The first numeric, date or date-time range `FILTER` (or `ORDER BY … LIMIT`) on a property after
  a start no longer waits seconds for its range index (#1327): the index is built from the store's
  count of quads per value instead of decoding every quad (5.7 s → 50 ms for 4 million offers),
  and `serve` builds the indexes of such properties at start, before the map (logged as
  `ds: range indexes: N built in S s`; `--no-warm-up` leaves them to the first query).
