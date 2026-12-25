- A shape with `tts:` settings that targets several classes, such as one that puts two classes in a
  profile, no longer hides all but one of them: Search, the Records page, the REST and GraphQL
  APIs and the map list each class with its own records and properties. Where such a shape
  replaces the generated ones, each class goes by its own local name, not by the `tts:key` and
  name of the shape (#1916).
