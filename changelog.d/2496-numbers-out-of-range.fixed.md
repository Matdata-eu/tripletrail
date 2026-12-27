- A number at the end of its range no longer overflows (#2496): `st:ST_InteriorRingN` has no value
  for the smallest integer, and routing refuses a start time whose year or hour is too large to count
  with, where it computed with a wrong time.
