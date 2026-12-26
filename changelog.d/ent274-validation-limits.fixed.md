- A SHACL validation keeps to the request's timeout and stops when its client goes away, for every
  request that validates: the SHACL service, `validate` and `infer`, the preview of a shapes edit,
  the check of a record that is written, and shapes that filter a route (enterprise #274).
