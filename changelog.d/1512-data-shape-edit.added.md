- `PATCH /{ds}/data-shape?shape=IRI` changes a SHACL node shape that the data holds, in its own
  graph (#1512): one commit that touches only the triples the change is about, under the
  caller's graph access, with `If-Match` against changes made meanwhile. `GET` says whether the
  caller may change it, and why not. See [Shapes in the data](docs/server.md#shapes-in-the-data).
