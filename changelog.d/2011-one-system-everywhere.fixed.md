- `st:` functions that still calculated with two coordinate systems as if they were one, such as
  `ST_LineLocatePoint`, `ST_ClosestPoint`, `ST_AddPoint`, `ST_SetPoint`, `ST_Azimuth` and
  `ST_Rotate`, give no value for them and a warning, as the other `st:` functions do
  ([#2011](https://github.com/Matdata-eu/tripletrail/issues/2011)).
