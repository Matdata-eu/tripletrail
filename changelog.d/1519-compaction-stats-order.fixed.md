- `/$/stats` no longer shows a finished compaction (`compactions.runs`) next to the dead-term
  count from before it: the fresh count is stored before the run is counted, and read after it.
