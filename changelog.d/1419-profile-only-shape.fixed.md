- A node shape whose only `tts:` annotation is `tts:inProfile` refines the class's generated
  shape instead of replacing it (#1419): putting a class in a profile no longer takes its
  geometry and properties away, so it stays on the map, in Search's facets and on describe
  pages. Such a class keeps the ids it has without the shape (`Station` in the REST API, Search
  and the map), where the replacing shape had given it one of its own (`station`).
