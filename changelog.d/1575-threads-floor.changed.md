- `serve` starts at least 8 worker threads by default (`--threads`), also on a machine or
  container with fewer cores, where it started one per core. With one core, a long request held
  up every other request until it was done (#1575).
