- `load`, `serve --load`, `query`, `update`, `validate`, `convert`, `canon` and `diff` read
  gzipped RDF files such as `kg.nq.gz`, the backups the server writes among them. A file that is
  cut off is an error, and nothing of it is loaded (#2063).
