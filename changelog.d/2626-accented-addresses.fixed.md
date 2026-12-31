- With `--base-iri`, a resource whose IRI has a letter outside ASCII (`…/id/Liège`) can be opened at
  its own address, which clients send as `/id/Li%C3%A8ge` (#2626). It answered 404. See
  [Linked Data](docs/server.md#linked-data).
