- Behind a reverse proxy under a path (`--base-path`), the tools app's maps start again: the
  Map tool, Search's map and Explore's map loaded MapLibre with the base path twice
  (`/tt/tt/~/assets/…`) and failed (#1462).
