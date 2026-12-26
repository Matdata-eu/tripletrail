- The OGC API's `/conformance` names the classes of Part 4 (create, replace, update and delete)
  only to a caller who may write the dataset, and not for a read-only dataset. It named them to
  everyone, so a client offered editing that was then refused. For a key that may only add,
  `OPTIONS` and the OpenAPI definition no longer name `PUT` and `DELETE` (#2199).
