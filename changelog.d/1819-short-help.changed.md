- `tripletrail --help` has one short line per command; `tripletrail COMMAND --help` keeps the long
  text (#1819). `tripletrail load` ends with the number of quads in the dataset, and writes its
  `load step` lines only for a file that took 10 seconds or more, or with the new `--verbose`.
