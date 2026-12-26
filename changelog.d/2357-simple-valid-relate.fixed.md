- `st:ST_IsSimple` and `geof:isSimple` are false for lines where one ends in the middle of another,
  and no longer false for polygons that share an edge. `st:ST_IsValid` is false for a polygon whose
  ring is flat. `st:ST_Relate` and `geof:relate` give no boundary to lines that close a ring together
  (#2357).
