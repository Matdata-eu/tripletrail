- The Server page of the web UI shows more of what the server already keeps: memory in use
  against `--memory-limit`, free disk, requests now and per minute, result cache hits, and a row
  per dataset with its triples, size on disk and in memory, requests per minute, cache hits,
  spatial index, last write and last backup. Each figure has a unit and a one-line explanation,
  and the page refreshes every 10 seconds while it is shown. `GET /$/server` adds
  `requestsInFlight`, `threads`, `slowQueryMs`, `residentBytes`, `memoryLimit` and
  `freeDiskBytes`; `GET /$/stats` adds `resultCache` per dataset (#1223).
