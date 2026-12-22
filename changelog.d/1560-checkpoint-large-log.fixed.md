- A dataset written right after it opened, while the files of a checkpoint larger than 1 GiB
  were still being checked, kept its write-ahead log however large it grew, and a server
  stopped then left it too: every later open replayed the whole log, which for one write of
  11 million changes took 2.5 minutes and 10 GB of memory. The log is now folded into a
  checkpoint as soon as the check ends, and a store that closes or a server that stops waits
  for the check and folds it (#1560).
