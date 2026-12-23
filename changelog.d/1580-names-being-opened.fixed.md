- After a restart, a dataset or alias created through the admin API under the name of a dataset
  that was still being opened took its place: writes went to the new one, and
  `.datasets.json` forgot the one on disk, whose files stayed as they were. Such a request, a
  swap to that name and its removal now answer `503` with `Retry-After` until the dataset is
  open (#1580).
