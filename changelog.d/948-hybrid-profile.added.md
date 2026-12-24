- `profiles/era-hybrid.rq`: one routing network over all of RINF (#948). It uses the micro
  topology where a country publishes it, the running tracks of the sections of line elsewhere,
  and links between national networks, which it infers from operational points with the same
  identifier. On the public data 92 % of the pairs of operational points connect, against 17 %
  over the sections alone, and Oslo to Stockholm has a route. Each edge says whether it is
  published or inferred. See [Network profiles](docs/routing.md#network-profiles).
