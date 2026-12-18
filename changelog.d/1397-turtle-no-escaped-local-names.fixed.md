- Turtle and TriG no longer write prefixed names with escaped local names (#1397): an IRI
  whose local name would need a `\` escape (a `/`, `%` or `#` in it, a final `.`) is written
  as the full IRI, so a describe page shows `<http://data.europa.eu/949/habd/a>` instead of
  `era:habd\/a`. A more specific prefix that fits without escapes is still used. See
  [Linked Data](docs/server.md#linked-data).
