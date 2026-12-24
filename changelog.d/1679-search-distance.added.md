- The nearest results first (#1679): a search with an `area` or a `near` takes
  `"sort": {"distance": "area"}` or `{"distance": "near"}`, and each row then has its `distance` in
  metres, also in the CSV. See [the search builder](docs/server.md#the-search-builder).
  The Search page has a **Sort** menu, with **Nearest first** once a place is chosen, and shows the
  distance in the table, the cards and the map's list.
