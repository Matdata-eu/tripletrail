- A query's timeout also stops the filter, `BIND`, `DISTINCT` or `GROUP BY` that follows a large join.
  They ran on to their end first, seconds after the timeout (#1959).
