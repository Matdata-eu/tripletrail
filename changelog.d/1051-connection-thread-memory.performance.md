- An idle connection takes about 35 KB instead of about 490 KB (#1051): on Linux the threads
  that read connections take their memory from a small pool without transparent huge pages,
  while the threads that answer requests keep them. 1,000 idle connections took 531 MB and now
  take 79 MB; queries and loads stay within 10% of their speed. See
  [main options](docs/server.md#main-options).
