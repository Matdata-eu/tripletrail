- A query with more than 30 `REGEX` and `REPLACE` counts all its compiled patterns against
  `--query-memory`, and compiles each once.
- Large fixed patterns of `REGEX` and `REPLACE` stop with the query's timeout too, and the limits of
  patterns that ignore case hold however the pattern asks for it.
