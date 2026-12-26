- `st:ST_Relate`, `st:ST_Contains`, `geof:sfCrosses` and the other relations are right for lines
  that cross a polygon or another line at a place that has no exact coordinates. A line that is
  part of a multi-line could count as not contained in it (#2400).
