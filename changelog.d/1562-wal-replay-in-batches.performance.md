- Opening a store replays its write-ahead log from the file in batches of 262,144 changes, rather
  than holding the whole log in memory as decoded quads (#1562). A store with a 550 MB log of 10M
  changes now opens under a 500 MB memory limit, where it needed more than 1.5 GB before; the open
  takes about 55 s rather than 42 s. A read-write open also folds a log larger than 256 MB, which a
  crash or a kill can leave, into a new checkpoint, so the next open does not replay it again.
