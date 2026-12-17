- The Search page's number facets show a small bar chart of the values among the results the
  other filters leave; a click or a drag over bars sets the range. `/{ds}/search/values` takes
  `buckets=N` (1 to 50) and answers a number key's range, total and per-bucket counts (#1270).
