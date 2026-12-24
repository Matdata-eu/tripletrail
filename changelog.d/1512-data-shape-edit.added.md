- The Shapes page edits SHACL shapes that the data holds in their own graph (#1512). It names the
  graph and asks first, as the data keeps no versions of its shapes, and refuses to overwrite a
  shape that changed meanwhile. The dataset's own set stays a choice. `PATCH
  /{ds}/data-shape?shape=IRI` does the same for scripts: one commit that touches only the
  triples the change is about, under the caller's graph access, with `If-Match`; `GET` says
  whether the caller may change the shape, and why not. A property added to such a shape on the
  Diagram goes to its graph too (#1647). See
  [Shapes that come with the data](docs/guide/10-maps-and-apis.md#shapes-that-come-with-the-data)
  and [Shapes in the data](docs/server.md#shapes-in-the-data).
