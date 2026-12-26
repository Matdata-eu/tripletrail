- The clients read your own write from a replica (#2099). In JavaScript, `update` and the graph
  store writes give the write's `version` (and `replicas`), and reads take `minVersion`. In Python, a
  dataset has `last_version` after a write, and `query` and `dump` take `min_version`. With `--cors`,
  pages may use the headers behind this.
