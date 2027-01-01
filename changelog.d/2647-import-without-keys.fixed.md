- A CSV import (`POST /{ds}/api/import`) in which no column goes to a key, `id` or the geometry is
  refused with 400. It wrote an empty record for each row (#2647).
