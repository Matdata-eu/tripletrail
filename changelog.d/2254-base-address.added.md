- A base address for files with relative IRIs: `--base` on `load`, `query`, `update`, `validate`,
  `infer`, `entail` and `diff`, `?base=` on Graph Store requests, and a field in **Add data** when
  a file needs it. Without one, the error says what is missing (#2254).
