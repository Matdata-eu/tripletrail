- A number is found and counted however it is written: `rating=400` in the OGC API, the REST API
  and the map's filters finds `400`, `400.0` and `400e0`, as `filter=rating=400` did, and a
  facet lists that number once with all its features. Facets, `/search/values` and the tiles'
  `value` and `prop.` give a number the shortest way (`400` for `400.0`) (#1751).
