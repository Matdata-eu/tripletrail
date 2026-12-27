- A query with more than 30 `REGEX` and `REPLACE` counts all its compiled patterns against
  `--query-memory`, and compiles each once.
- Large fixed patterns of `REGEX` and `REPLACE` stop with the query's timeout too, and the limits of
  patterns that ignore case hold however the pattern asks for it.
- The limits of patterns also hold for `fn:matches`, for the `matches` conditions of the Search API,
  where a request with too many large ones gets a 422, for `tts:labelStrip` and for the option
  `archive.matches`. A pattern may hold about 3,000 classes such as `\W` or `\p{L}`.
