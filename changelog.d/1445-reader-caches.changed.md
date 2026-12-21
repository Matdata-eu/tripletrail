- What the REST API, GraphQL and the Search page keep of a dataset (its collections per reader,
  the GraphQL schemas and the class counts) now belongs to the dataset (#1445): deleting or
  replacing it frees them, `/$/stats` and `/$/metrics` show them as `readerCaches`, and a
  dataset over its memory quota drops them after the map's caches and before its indexes.
