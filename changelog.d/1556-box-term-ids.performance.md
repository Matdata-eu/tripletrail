- A spatial test against a large constant box under `--query-memory` keeps the index: when
  its candidates' literals would pass the query's memory, they join as a table of their term
  ids (8 bytes each) instead of being left to the `FILTER`. On a European rail network at
  `64M`, a filtered map query takes 1.9 s instead of 5 s, and 8 concurrent ones add 185 MB
  (#1556). `/explain` counts these as `id_blocks`.
