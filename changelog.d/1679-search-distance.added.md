- The nearest results first (#1679): a search with an `area` or a `near` takes
  `"sort": {"distance": "area"}` or `{"distance": "near"}`, and each row then has its `distance` in
  metres, also in the CSV. See [the search builder](docs/server.md#the-search-builder).
