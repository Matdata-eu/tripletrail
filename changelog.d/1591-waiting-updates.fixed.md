- An update with `FILTER(?a = ?b)` that had to wait for another write could miss matches, and so
  add or remove too few triples: when that write gave the first numbers or other literals to a
  property that had only IRIs until then. The filter is now judged on the data the update runs
  on, not on what the store held before it waited (#1591).
- An update that waits for another write to finish no longer keeps an old copy of the recent
  changes in memory for every commit meanwhile, so many large updates at once take less memory
  (#1591).
