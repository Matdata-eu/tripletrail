- Python: `dump(path)` without a format takes it from the path's extension, as pyoxigraph does,
  and refuses an extension it doesn't know. It wrote N-Quads or N-Triples whatever the file's
  name (#2426).
