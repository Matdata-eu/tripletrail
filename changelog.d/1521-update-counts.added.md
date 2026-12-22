- An update says what it changed: the `TripleTrail-Added` and `TripleTrail-Removed` headers, and
  `{"added": n, "removed": m}` with `Accept: application/json`. The counts are net, over the whole
  request, so a guarded write can tell whether its guard held. Callers who can't read the whole
  dataset aren't told. In Python, `Engine.update` and `RemoteDataset.update` return the counts.
