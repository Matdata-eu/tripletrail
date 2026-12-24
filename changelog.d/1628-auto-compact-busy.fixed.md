- A dataset that is written to all the time is now compacted by itself. The automatic compaction
  waited for a minute without writes, so it never started there. After a day without such a
  minute, or half of `--auto-compact-window`, it now runs beside the writes. `/$/stats/{name}`
  says what it waits for (`compactionWaits`), and after several tries that gave up it waits
  longer between them (#1628).
