- Search near another class (#1677): `near` in the model of `/{ds}/search/results`,
  `/search/values` and `/search/sparql` keeps the resources within a distance of those of another
  class, which can have conditions of their own: the signals at most 50 m from an open level
  crossing are
  `{"class": "Signal", "near": {"class": "LevelCrossing", "dist": 50, "where": [{"key": "status", "op": "is", "value": "open"}]}}`.
  See [the search builder](docs/server.md#the-search-builder).
