- `profiles/era-sol-tracks.rq`: a routing network over RINF sections of line with one edge per
  running track (#1676). A route names the track it uses, and a compatibility rule or a
  constraint judges that track instead of the whole section. The section, country,
  infrastructure manager and line speed are columns, and a section without a published track is
  still an edge. [Network profiles](docs/routing.md#network-profiles) says which profile suits
  which data.
