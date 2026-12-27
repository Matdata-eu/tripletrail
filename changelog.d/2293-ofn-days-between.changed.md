- **Change in behaviour:** `ofn:daysBetween` counts as GraphDB does: whole days of 24 hours, and
  never negative. `tt:daysBetween` still counts from date to date, negative when the second is
  earlier (#2293).
