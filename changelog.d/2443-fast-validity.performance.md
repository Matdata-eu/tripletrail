- `st:ST_IsValid`, `st:ST_IsValidReason` and `st:ST_IsValidDetail` are fast for detailed borders,
  and with them `st:ST_MakeValid` and `st:ST_SimplifyPreserveTopology` of valid areas (#2443). A
  ring that goes back along itself is invalid, as in PostGIS.
