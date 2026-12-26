- **`/{dataset}/sparql` takes queries only, as on Fuseki.** Updates go to `/{dataset}/update` or
  `/{dataset}`; one sent to `/sparql` is refused with `400` or `415` and a message that names the
  address to use.
  The web UI's Query page does so by itself, also for the queries it saves in a dataset, and the
  Python and JavaScript clients did already. The Service Description of `/sparql` and `/query` no
  longer lists SPARQL Update. Workspaces are unchanged. See
  [which addresses write](docs/guide/11-fuseki.md#the-same-requests).
