- A read replica logs a warning when its leader has a shape pack or own shapes, which a replica
  does not copy, and when a dataset without them is promoted (#2179). The documentation said in one
  place that a replica takes its leader's shapes; it now says how to put them on the new leader.
