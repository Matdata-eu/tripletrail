- An online compaction waits for a build of the spatial index and for the end of a write, as it
  does for queries. Before, a build in the background could panic when the compaction replaced
  the data under it (#1611).
