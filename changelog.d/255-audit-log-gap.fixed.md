- **Enterprise:** entries that could not be written to the audit log are no longer missing
  without a trace: the next line has their number (`lost`) and the time of the first
  (`lostSince`), `tripletrail audit verify` prints the gap and exits 3, and `audit report`
  warns (enterprise #255).
