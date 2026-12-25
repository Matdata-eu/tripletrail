- Python: reading the result of `Engine.query` in another thread raises a `RuntimeError` that says what
  to do. It was a panic, which `except Exception` does not catch. The results of a remote query can
  be read in any thread (#2039).
