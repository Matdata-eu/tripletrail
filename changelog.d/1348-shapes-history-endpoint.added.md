- `GET /$/datasets/{name}/shapes/history` lists the changes of a dataset's shapes as JSON, newest
  first: who, when, the note, and each shape and field changed with old and new values;
  `shape=` filters by shape, `limit=` and `before=` page (#1348).
