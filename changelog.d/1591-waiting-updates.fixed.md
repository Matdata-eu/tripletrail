- An update that waits for another write to finish no longer keeps the store as it was when the
  update came, which left an old copy of the recent changes in memory for every commit
  meanwhile: many large updates at once take less memory. Its `FILTER(?a = ?b)` joins are now
  also judged on the data the update runs on, not on what the store held before it waited
  (#1591).
