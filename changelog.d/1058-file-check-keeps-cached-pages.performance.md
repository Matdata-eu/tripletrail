- The background check of a large store's files (over 1 GiB) leaves in memory the pages that
  were there before it read them, and drops only those it brought in. It dropped them all, so a
  store just loaded went cold within seconds of opening and its first queries read the indexes
  from disk: BSBM explore Q7, Q8 and Q10 at 100M triples took 15 to 35 ms on average against
  2 ms at their fastest (#1058).
