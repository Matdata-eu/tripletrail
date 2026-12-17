- The query planner sizes a property path with both ends free from its start, as it is read,
  not from its rarer end. A `UNION` branch looked up for each row of a `VALUES` block, such as
  `?f (ex:hasPart|^ex:isPartOf)/(ex:tent/ex:corridor|ex:corridor) ?v` with a rare corridor,
  started from that end for every row: 2.7 s for 50 RINF sections of line, now 3 ms (#1319).
