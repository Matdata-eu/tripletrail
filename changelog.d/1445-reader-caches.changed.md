- What the REST API, GraphQL and the Search page keep of a dataset (its collections per reader,
  the GraphQL schemas and the class counts), and the shapes history read so far, now belong to
  the dataset (#1445): deleting or replacing it frees them, `/$/stats` and `/$/metrics` show
  them as `readerCaches`, and a dataset over its memory quota drops them after the map's caches
  and before its indexes. Queries on the shapes history no longer wait on each other.
