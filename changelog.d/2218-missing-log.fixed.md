- A dataset directory whose current write-ahead log (`wal-n.log`) is missing no longer opens
  without its last writes and without a message: it is refused, read-write and read-only, with
  an error that names the file and says how to go on. `open_read_only` of a directory that holds
  no store is an error too, not an empty dataset (#2218).
