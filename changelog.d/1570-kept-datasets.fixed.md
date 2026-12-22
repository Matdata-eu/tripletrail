- Datasets and aliases made through the admin API came back after a restart only if a start
  flag named them, so a swap-based release answered 404 on its alias after one. A server with
  `--location` now keeps them in `<location>/.datasets.json`, with each dataset's mode,
  union default graph and kept entailment, and serves them again at start. A start flag wins for
  a dataset it names, and `--alias` no longer undoes the last swap. `POST /$/datasets` answers
  `"kept": false` for a dataset that can't be kept (#1570).
