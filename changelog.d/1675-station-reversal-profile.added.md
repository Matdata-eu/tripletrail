- `profiles/era-micro-stations.rq`: a routing network over RINF micro topology where trains
  reverse only on track elements inside an operational point, never on the line (#1675). What a
  reversal costs is one number in the query. On Norway's public data it connects 89 % of the
  pairs of track elements, against 60 % without reversals. See
  [Network profiles](docs/routing.md#network-profiles).
