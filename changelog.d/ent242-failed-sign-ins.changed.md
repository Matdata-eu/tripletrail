- A known API key or token now works also while its address is sending too many unknown ones:
  after ten in a minute, only the next unknown ones get 429. Wrong passwords are counted apart
  from unknown keys. See [authentication](docs/server.md#authentication).
