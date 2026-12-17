- The range indexes that `serve` builds at start (#1327) now stay within an eighth of the
  dataset's `maxMemory` or of `--memory-limit` (#1331). The indexes past it are left to the
  first query that needs them, and the log line says how many were left.
