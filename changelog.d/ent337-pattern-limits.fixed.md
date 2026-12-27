- A pattern of `REGEX`, `REPLACE` or `sh:pattern` may have 250,000 bytes, with `\i` and `\c`
  written out, and those of one shapes graph take 200 MB at most when compiled. Patterns that
  differ per row stop with the query's timeout.
